#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Accepted-resource accounting and identity-bound artifact evidence regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Accepted-resource accounting and identity-bound artifact evidence regressions.
    use core::cmp::Ordering;

    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::events::{Category, EventFilter, EventStore, Severity};
    use dashboard_configurator::resources::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Resource counts match actual JSON/EAV/saved-envelope bytes without changing save state; selection affects only
    /// envelope identity/size.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn actual_serializations_and_read_only_saved_envelope_share_bytes() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let before_status = editor.save_status();
        let before_revision = editor.revision();
        let saved = editor.saved_envelope_json().checked()?;
        check_eq!(editor.save_status(), before_status);
        check_eq!(editor.revision(), before_revision);
        let mut cache = ResourceCache::default();
        let report = cache.inspect(&editor).checked()?;
        check_eq!(report.availability, ResourceAvailability::Current);
        let current = report.accepted.checked()?;
        check_eq!(current.eav_bytes, editor.export_binary().checked()?.len());
        check_eq!(current.json_bytes, editor.export_json().checked()?.len());
        check_eq!(current.saved_bytes, saved.len());
        check_eq!(current.saved_overhead, saved.len() - current.json_bytes);
        check_eq!(current.limits.eav_bytes, MAX_FILE_BYTES);
        check_eq!(current.limits.json_bytes, MAX_JSON_BYTES);
        check_eq!(current.limits.saved_bytes, MAX_SAVED_BYTES);
        check_eq!(editor.begin_save().checked()?.json(), saved);

        // Selection changes persisted envelope bytes and stamp, not EAV bytes.
        let eav = editor.export_binary().checked()?;
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1),
            }),
            Ok(editor.revision())
        );
        let selected = cache.inspect(&editor).checked()?.accepted.checked()?;
        check_eq!(editor.export_binary().checked()?, eav);
        check!(selected.stamp != current.stamp);
        check!(selected.saved_bytes != current.saved_bytes);
        Ok(())
    }

    #[test]
    /// Pending JSON hides current exportability even when editor stamp and cached accepted report remain unchanged.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn blocked_json_rechecks_readiness_even_with_unchanged_editor_stamp() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut cache = ResourceCache::default();
        let current = cache.inspect(&editor).checked()?.accepted.checked()?;
        let stamp = editor.stamp();
        let handle = editor.open_json().checked()?;
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::Current
        );
        let text = editor.export_json().checked()?;
        let parse = editor.set_json_text(handle, text).checked()?;
        check_eq!(editor.stamp(), stamp);
        let blocked = cache.inspect(&editor).checked()?;
        check_eq!(
            blocked.availability,
            ResourceAvailability::LastAccepted(ActionBlock::JsonPending)
        );
        check_eq!(blocked.accepted.checked()?.stamp, current.stamp);
        editor.finish_json_parse(parse).checked()?;
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::LastAccepted(ActionBlock::JsonPending)
        );
        editor.discard_json().checked()?;
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::Current
        );
        Ok(())
    }

    #[test]
    /// Invalid draft, active pointer and import block admission; storage failure leaves a valid exportable project.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn invalid_pointer_import_and_storage_failure_are_distinct() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut cache = ResourceCache::default();
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::ViewName(1), String::new()),
            Ok(editor.revision())
        );
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::NotExportable(ActionBlock::InvalidDraft)
        );
        check_eq!(editor.discard_raw(), Ok(editor.revision()));
        let pointer = editor.begin_pointer(7, PointerTarget::Widget(1)).checked()?;
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::NotExportable(ActionBlock::PointerActive)
        );
        editor.cancel_pointer(pointer).checked()?;
        let import = editor.begin_import().checked()?;
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::NotExportable(ActionBlock::ImportPending)
        );
        editor.cancel_import(import).checked()?;
        let save = editor.begin_save().checked()?;
        check_eq!(
            editor.acknowledge_save(save.token(), Err(StorageFailure::Unavailable)),
            Err(EditorError::Storage(StorageFailure::Unavailable))
        );
        check_eq!(editor.save_status(), SaveStatus::Failed(StorageFailure::Unavailable));
        check_eq!(
            cache.inspect(&editor).checked()?.availability,
            ResourceAvailability::Current
        );
        check!(editor.export_binary().is_ok());
        Ok(())
    }

    #[test]
    /// Maximum view/widget counts and mixed spans report occupied-cell masks rather than equating widgets with cells.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn maximum_counts_and_mixed_spans_use_actual_occupied_cells() -> Result<(), String> {
        let mut config = default_config();
        config.views.clear();
        config.widgets.clear();
        for view in 1..=8_u8 {
            config
                .views
                .push(View {
                    orientation: None,
                    id: view,
                    name: format!("View {view}").as_str().try_into().checked()?,
                })
                .checked()?;
            for cell in 0..8_u8 {
                let id = u16::from(view - 1) * 8 + u16::from(cell) + 1;
                config
                    .widgets
                    .push(default_widget(
                        Channel::Oil,
                        id,
                        view,
                        Placement {
                            column: cell & 3,
                            row: cell >> 2_u32,
                            span: Span::OneByOne,
                        },
                    ))
                    .checked()?;
            }
        }
        let editor = Editor::new(config).checked()?;
        let report = ResourceCache::default()
            .inspect(&editor)
            .checked()?
            .accepted
            .checked()?;
        check_eq!((report.views_used, report.widgets_used), (MAX_VIEWS, MAX_WIDGETS));
        check_eq!(report.views.len(), MAX_VIEWS);
        check!(
            report
                .views
                .iter()
                .all(|view| view.occupied_mask == 0xFF && view.occupied_cells == 8 && view.widget_count == 8)
        );

        let mut raw_config = default_config();
        raw_config.widgets.clear();
        for (id, placement) in [
            (
                1,
                Placement {
                    column: 0,
                    row: 0,
                    span: Span::TwoByTwo,
                },
            ),
            (
                2,
                Placement {
                    column: 2,
                    row: 0,
                    span: Span::TwoByOne,
                },
            ),
            (
                3,
                Placement {
                    column: 2,
                    row: 1,
                    span: Span::OneByOne,
                },
            ),
        ] {
            raw_config
                .widgets
                .push(default_widget(Channel::Oil, id, 1, placement))
                .checked()?;
        }
        let alternate_editor = Editor::new(raw_config).checked()?;
        let view = ResourceCache::default()
            .inspect(&alternate_editor)
            .checked()?
            .accepted
            .checked()?
            .views
            .first()
            .checked()?
            .clone();
        check_eq!(view.occupied_mask, 0x7F);
        check_eq!(view.occupied_cells, 7);
        check_eq!(view.widget_count, 3);

        Ok(())
    }

    #[test]
    /// Source reports preserve catalogue evidence/unavailability and canonical units without claiming exact ECU
    /// support.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn source_catalogue_and_unit_basis_are_explicitly_unqualified() -> Result<(), String> {
        let editor = Editor::try_default().checked()?;
        let report = ResourceCache::default()
            .inspect(&editor)
            .checked()?
            .accepted
            .checked()?;
        check_eq!(report.sources.len(), Channel::ALL.len());
        let water = report.sources.get(Channel::Water.index()).checked()?;
        check_eq!(water.channel, Channel::Water);
        check_eq!(
            water.configured.evidence,
            definition(water.configured.definition).evidence
        );
        check_eq!(water.status, SourceSelectionStatus::ExecutableSelectionUnqualified);
        check_eq!(
            water.catalogue_references,
            definition(water.configured.definition).references()
        );
        check!(water.catalogue_references.len() >= 2);
        let egt = report.sources.get(Channel::Egt.index()).checked()?;
        check_eq!(egt.catalogue_unavailable, Some(UnavailableReason::SensorUnresolved));
        let boost = report.sources.get(Channel::Boost.index()).checked()?;
        check_eq!(
            boost.status,
            SourceSelectionStatus::Unavailable(UnavailableReason::ScalingUnresolved)
        );
        let lambda = report.sources.get(Channel::Lambda.index()).checked()?;
        check_eq!(
            lambda.status,
            SourceSelectionStatus::Unavailable(UnavailableReason::CandidateDecoder)
        );
        check_eq!(canonical_unit(Channel::Boost), "bar");
        check_eq!(canonical_unit(Channel::Lambda), "\u{3bb}");
        check_eq!(canonical_unit(Channel::Oil), "\u{b0}C");
        check_eq!(canonical_unit(Channel::Battery), "V");
        check_eq!(boost_display_unit(true), "PSI");
        check_eq!(
            (report.stoich_ratio).partial_cmp(&(editor.preview().stoich())),
            Some(Ordering::Equal)
        );
        check_eq!(
            (report.afr_for_lambda(1.0)).partial_cmp(&(report.stoich_ratio)),
            Some(Ordering::Equal)
        );
        Ok(())
    }

    #[test]
    /// Disabled source, requested polling off and unresolved transport route remain distinct resource statuses.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn source_status_separates_disabled_poll_off_and_unresolved_route() -> Result<(), String> {
        let mut config = default_config();
        *config.sources.get_mut(Channel::Water.index()).checked()? =
            definition(DefinitionId::Disabled).source(Channel::Water);
        config.sources.get_mut(Channel::Oil.index()).checked()?.poll = Poll::Off;
        config.sources.get_mut(Channel::Battery.index()).checked()?.route = Route::Unknown;
        let editor = Editor::new(config).checked()?;
        let sources = ResourceCache::default()
            .inspect(&editor)
            .checked()?
            .accepted
            .checked()?
            .sources;
        check_eq!(
            sources.get(Channel::Water.index()).checked()?.status,
            SourceSelectionStatus::Disabled
        );
        check_eq!(
            sources.get(Channel::Oil.index()).checked()?.status,
            SourceSelectionStatus::PollOff
        );
        check_eq!(
            sources.get(Channel::Battery.index()).checked()?.status,
            SourceSelectionStatus::RouteUnknown
        );

        Ok(())
    }

    #[test]
    /// Resource widget rows retain configured primary/secondary units while canonical channel units remain unchanged.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn widget_rows_preserve_configured_readouts_and_secondary_units() -> Result<(), String> {
        let mut config = default_config();
        config.widgets.clear();
        let mut boost = default_widget(
            Channel::Boost,
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::TwoByOne,
            },
        );
        boost.advanced.readout = Readout::Kpa;
        boost.advanced.secondary = Secondary::Psi;
        config.widgets.push(boost).checked()?;
        let mut water = default_widget(
            Channel::Water,
            2,
            1,
            Placement {
                column: 2,
                row: 0,
                span: Span::OneByOne,
            },
        );
        water.advanced.readout = Readout::Fahrenheit;
        config.widgets.push(water).checked()?;
        config
            .widgets
            .push(default_widget(
                Channel::Lambda,
                3,
                1,
                Placement {
                    column: 0,
                    row: 1,
                    span: Span::TwoByOne,
                },
            ))
            .checked()?;
        let editor = Editor::new(config).checked()?;
        let report = ResourceCache::default()
            .inspect(&editor)
            .checked()?
            .accepted
            .checked()?;
        check_eq!(report.widgets.first().checked()?.channel, WidgetChannel::Boost);
        check_eq!(report.widgets.first().checked()?.readout, Readout::Kpa);
        check_eq!(report.widgets.first().checked()?.secondary, Secondary::Psi);
        check!(report.widgets.first().checked()?.capabilities.secondary);
        check_eq!(report.widgets.get(1).checked()?.readout, Readout::Fahrenheit);
        check_eq!(report.widgets.get(2).checked()?.readout, Readout::LambdaAndAfr);
        check_eq!(
            canonical_unit(report.widgets.get(2).checked()?.channel.scalar().checked()?),
            "\u{3bb}"
        );

        Ok(())
    }

    /// Independent opt-in state for one build feature.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Toggle {
        /// Feature included in the requested build.
        Enabled,
        /// Feature excluded from the requested build.
        Disabled,
    }

    /// Synthetic full option identity; fields independently participate in equality.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Options {
        /// Vehicle/demo selection label.
        mode: &'static str,
        /// Named clock profile identity.
        profile: &'static str,
        /// Requested CPU clock in MHz.
        cpu: u32,
        /// Requested SPI clock in MHz.
        spi: u32,
        /// Requested regulator voltage in millivolts.
        voltage_mv: u16,
        /// Cargo optimization profile label.
        optimization: &'static str,
        /// Enabled feature names in identity order.
        features: &'static [&'static str],
        /// Outlined-render feature selection.
        outline: Toggle,
        /// Parallel rendering feature selection.
        parallel: Toggle,
        /// Forced full-frame transfer feature selection.
        full_frame: Toggle,
        /// Frame tracing feature selection.
        frame_trace: Toggle,
        /// Tearing-effect observation tracing selection.
        te_trace: Toggle,
        /// Explicit Expert-overclock option acknowledgment.
        expert: Toggle,
    }
    /// Returns a complete synthetic build-option record used only for equality/identity tests.
    fn options() -> Options {
        Options {
            mode: "Vehicle",
            profile: "stock",
            cpu: 150,
            spi: 37,
            voltage_mv: 1100,
            optimization: "release3",
            features: &["frame-trace", "te-trace"],
            outline: Toggle::Enabled,
            parallel: Toggle::Enabled,
            full_frame: Toggle::Disabled,
            frame_trace: Toggle::Enabled,
            te_trace: Toggle::Enabled,
            expert: Toggle::Disabled,
        }
    }
    /// Returns populated synthetic provenance identities, not hashes of a measured local build.
    fn ids() -> IdentityView<'static> {
        IdentityView {
            source_inventory: Some("source-a"),
            compiler: Some("rustc-a"),
            toolchain: Some("nightly-a"),
            tools: Some("tools-a"),
        }
    }
    /// Returns synthetic RAM/flash/stack byte facts for artifact matcher admission tests.
    fn facts() -> TargetMeasurements {
        TargetMeasurements {
            static_ram_bytes: Some(458_296),
            flash_bytes: Some(1_000_000),
            core0_stack_bytes: Some(8_192),
            core1_stack_bytes: Some(4_096),
        }
    }
    /// Returns all-required-gates-present-and-passed synthetic evidence for matcher tests.
    fn gates() -> GateEvidence {
        GateEvidence {
            elf: Some(true),
            flash_layout: Some(true),
            static_ram: Some(true),
            stack: Some(true),
            other_required: Some(true),
        }
    }

    #[test]
    /// Artifact matching requires live editor/session selection and all target measurements; equal bytes in another
    /// editor are stale.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn one_matcher_requires_complete_current_local_and_manifest_identity() -> Result<(), String> {
        let editor = Editor::try_default().checked()?;
        let selection = 1_u64;
        let opts = options();
        let current = CurrentEvidence {
            selection: Some(&selection),
            digest: Some("eav-sha256-a"),
            identities: ids(),
            options: Some(&opts),
        };
        let captured = CapturedAttempt {
            stamp: editor.stamp(),
            selection: &selection,
            digest: "eav-sha256-a",
            revision: editor.accepted_revision().get(),
            identities: ids(),
            options: &opts,
        };
        let artifact = ArtifactEvidence {
            digest: Some("eav-sha256-a"),
            revision: Some(editor.accepted_revision().get()),
            identities: ids(),
            options: Some(&opts),
            measurements: facts(),
            gates: gates(),
        };
        check_eq!(
            match_artifact(&editor, &current, &captured, None),
            ArtifactEvidenceState::NotMeasured
        );
        check_eq!(
            match_artifact(&editor, &current, &captured, Some(&artifact)),
            ArtifactEvidenceState::Matching
        );
        let replacement = Editor::try_default().checked()?;
        check_eq!(replacement.accepted_revision(), editor.accepted_revision());
        check_eq!(
            replacement.export_binary().checked()?,
            editor.export_binary().checked()?
        );
        check_eq!(
            match_artifact(&replacement, &current, &captured, Some(&artifact)),
            ArtifactEvidenceState::Stale
        );
        let mut blocked = Editor::try_default().checked()?;
        let pointer = blocked.begin_pointer(1, PointerTarget::Widget(1)).checked()?;
        let blocked_capture = CapturedAttempt {
            stamp: blocked.stamp(),
            ..captured
        };
        check_eq!(
            match_artifact(&blocked, &current, &blocked_capture, Some(&artifact)),
            ArtifactEvidenceState::Stale
        );
        blocked.cancel_pointer(pointer).checked()?;
        let missing = ArtifactEvidence {
            measurements: TargetMeasurements::default(),
            ..artifact
        };
        check_eq!(
            match_artifact(&editor, &current, &captured, Some(&missing)),
            ArtifactEvidenceState::Stale
        );
        let exhausted_selection = CurrentEvidence {
            selection: None,
            ..current
        };
        check_eq!(
            match_artifact(&editor, &exhausted_selection, &captured, Some(&artifact)),
            ArtifactEvidenceState::Stale
        );
        Ok(())
    }

    #[test]
    /// Each changed option/provenance/revision, missing target fact and failed/unknown gate independently invalidates a
    /// match.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn every_option_family_and_required_provenance_mismatch_is_stale() -> Result<(), String> {
        let editor = Editor::try_default().checked()?;
        let selection = 1_u64;
        let opts = options();
        let current = CurrentEvidence {
            selection: Some(&selection),
            digest: Some("digest"),
            identities: ids(),
            options: Some(&opts),
        };
        let captured = CapturedAttempt {
            stamp: editor.stamp(),
            selection: &selection,
            digest: "digest",
            revision: 0,
            identities: ids(),
            options: &opts,
        };
        let artifact = ArtifactEvidence {
            digest: Some("digest"),
            revision: Some(0),
            identities: ids(),
            options: Some(&opts),
            measurements: facts(),
            gates: gates(),
        };
        check_options(&editor, &current, &captured, &artifact)?;
        check_provenance(&editor, &current, &captured, &artifact)?;
        check_artifact(&editor, &current, &captured, &artifact)?;
        Ok(())
    }

    #[test]
    /// Host summaries enter bounded `HostTools` events with contextual severity, without embedding raw process stdout.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn helper_summaries_enter_only_the_existing_bounded_common_event_sink() -> Result<(), String> {
        let mut events = EventStore::default();
        let receipt = record_host_summary(&mut events, HostSummary::Connected, None, 1, None).checked()?;
        check!(events.get(receipt.seq).is_some());
        let failed_receipt =
            record_host_summary(&mut events, HostSummary::StageFailed, Some("redacted job 7"), 2, None).checked()?;
        check!(events.get(failed_receipt.seq).is_some());
        let records = events.snapshot(&EventFilter::default());
        check_eq!(records.records().len(), 2);
        check!(
            records
                .records()
                .iter()
                .all(|record| record.category == Category::HostTools)
        );
        check_eq!(records.records().get(1).checked()?.severity, Severity::Error);
        check_eq!(
            records.records().get(1).checked()?.subject.as_deref(),
            Some("redacted job 7")
        );
        check!(!records.records().get(1).checked()?.message.contains("stdout"));

        Ok(())
    }

    #[test]
    /// Resource occupancy tracks each resolved view grid and restores inherited geometry through undo.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn occupancy_reports_each_views_resolved_grid_after_override_and_undo() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let mut cache = ResourceCache::default();
        check_eq!(
            editor.apply(Edit::AddView {
                name: "Portrait".into(),
            }),
            Ok(editor.revision())
        );
        let view = editor.selection().view;
        check_eq!(
            editor.apply(Edit::SetViewOrientation {
                id: view,
                orientation: Some(Orientation::Portrait),
            }),
            Ok(editor.revision())
        );
        let report = cache.inspect(&editor).checked()?.accepted.checked()?;
        check_eq!(report.views.first().checked()?.geometry, Geometry::Landscape);
        check_eq!(report.views.get(1).checked()?.geometry, Geometry::Portrait);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(
            cache
                .inspect(&editor)
                .checked()?
                .accepted
                .checked()?
                .views
                .get(1)
                .checked()?
                .geometry,
            Geometry::Landscape
        );
        Ok(())
    }

    /// Compare `editor`, `current`, `captured` and `artifact` with changed options.
    ///
    /// # Errors
    /// Returns any variant that fails to invalidate the artifact.
    fn check_options(
        editor: &Editor,
        current: &CurrentEvidence<'_, u64, Options>,
        captured: &CapturedAttempt<'_, u64, Options>,
        artifact: &ArtifactEvidence<'_, Options>,
    ) -> Result<(), String> {
        let opts = captured.options;
        let check = |variant: Options| {
            let changed = CurrentEvidence {
                options: Some(&variant),
                ..*current
            };
            check_eq!(
                match_artifact(editor, &changed, captured, Some(artifact)),
                ArtifactEvidenceState::Stale,
                "{variant:?}"
            );
            Ok(())
        };
        check(Options {
            mode: "Demo",
            ..opts.clone()
        })?;
        check(Options {
            profile: "280-70",
            ..opts.clone()
        })?;
        check(Options {
            cpu: 280,
            ..opts.clone()
        })?;
        check(Options {
            spi: 70,
            ..opts.clone()
        })?;
        check(Options {
            voltage_mv: 1300,
            ..opts.clone()
        })?;
        check(Options {
            optimization: "release2",
            ..opts.clone()
        })?;
        check(Options {
            features: &["frame-trace"],
            ..opts.clone()
        })?;
        check(Options {
            outline: Toggle::Disabled,
            ..opts.clone()
        })?;
        check(Options {
            parallel: Toggle::Disabled,
            ..opts.clone()
        })?;
        check(Options {
            full_frame: Toggle::Enabled,
            ..opts.clone()
        })?;
        check(Options {
            frame_trace: Toggle::Disabled,
            ..opts.clone()
        })?;
        check(Options {
            te_trace: Toggle::Disabled,
            ..opts.clone()
        })?;
        check(Options {
            expert: Toggle::Enabled,
            ..opts.clone()
        })?;
        Ok(())
    }

    /// Compare `editor`, `current`, `captured` and `artifact` with missing or inconsistent provenance.
    ///
    /// # Errors
    /// Returns any variant that fails to invalidate the artifact.
    fn check_provenance(
        editor: &Editor,
        current: &CurrentEvidence<'_, u64, Options>,
        captured: &CapturedAttempt<'_, u64, Options>,
        artifact: &ArtifactEvidence<'_, Options>,
    ) -> Result<(), String> {
        let next_token = 2_u64;
        let changed = CurrentEvidence {
            selection: Some(&next_token),
            ..*current
        };
        check_eq!(
            match_artifact(editor, &changed, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        let bad_digest = CurrentEvidence {
            digest: Some("other"),
            ..*current
        };
        check_eq!(
            match_artifact(editor, &bad_digest, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        let bad_source = CurrentEvidence {
            identities: IdentityView {
                source_inventory: Some("source-b"),
                ..ids()
            },
            ..*current
        };
        check_eq!(
            match_artifact(editor, &bad_source, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        let bad_compiler = CurrentEvidence {
            identities: IdentityView {
                compiler: Some("rustc-b"),
                ..ids()
            },
            ..*current
        };
        check_eq!(
            match_artifact(editor, &bad_compiler, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        let bad_tools = CurrentEvidence {
            identities: IdentityView {
                tools: Some("tools-b"),
                ..ids()
            },
            ..*current
        };
        check_eq!(
            match_artifact(editor, &bad_tools, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        let missing = CurrentEvidence {
            identities: IdentityView {
                toolchain: None,
                ..ids()
            },
            ..*current
        };
        check_eq!(
            match_artifact(editor, &missing, captured, Some(artifact)),
            ArtifactEvidenceState::Stale
        );
        Ok(())
    }

    /// Compare `editor`, `current`, `captured` and `artifact` with artifact gate or measurement
    /// failures.
    ///
    /// # Errors
    /// Returns any variant that fails to invalidate the artifact.
    fn check_artifact(
        editor: &Editor,
        current: &CurrentEvidence<'_, u64, Options>,
        captured: &CapturedAttempt<'_, u64, Options>,
        artifact: &ArtifactEvidence<'_, Options>,
    ) -> Result<(), String> {
        let failed = ArtifactEvidence {
            gates: GateEvidence {
                stack: Some(false),
                ..gates()
            },
            ..*artifact
        };
        check_eq!(
            match_artifact(editor, current, captured, Some(&failed)),
            ArtifactEvidenceState::Stale
        );
        for unknown_gates in [
            GateEvidence { elf: None, ..gates() },
            GateEvidence {
                flash_layout: None,
                ..gates()
            },
            GateEvidence {
                static_ram: None,
                ..gates()
            },
            GateEvidence { stack: None, ..gates() },
            GateEvidence {
                other_required: None,
                ..gates()
            },
        ] {
            let incomplete = ArtifactEvidence {
                gates: unknown_gates,
                ..*artifact
            };
            check_eq!(
                match_artifact(editor, current, captured, Some(&incomplete)),
                ArtifactEvidenceState::Stale
            );
        }
        let wrong_manifest = ArtifactEvidence {
            digest: Some("wrong"),
            ..*artifact
        };
        check_eq!(
            match_artifact(editor, current, captured, Some(&wrong_manifest)),
            ArtifactEvidenceState::Stale
        );
        let wrong_revision = ArtifactEvidence {
            revision: Some((1_u64 << 53_u32) + 1),
            ..*artifact
        };
        check_eq!(
            match_artifact(editor, current, captured, Some(&wrong_revision)),
            ArtifactEvidenceState::Stale
        );
        let empty_identity = ArtifactEvidence {
            identities: IdentityView {
                compiler: Some(""),
                ..ids()
            },
            ..*artifact
        };
        check_eq!(
            match_artifact(editor, current, captured, Some(&empty_identity)),
            ArtifactEvidenceState::Stale
        );
        for missing_facts in [
            TargetMeasurements {
                static_ram_bytes: None,
                ..facts()
            },
            TargetMeasurements {
                flash_bytes: None,
                ..facts()
            },
            TargetMeasurements {
                core0_stack_bytes: None,
                ..facts()
            },
            TargetMeasurements {
                core1_stack_bytes: None,
                ..facts()
            },
        ] {
            let incomplete = ArtifactEvidence {
                measurements: missing_facts,
                ..*artifact
            };
            check_eq!(
                match_artifact(editor, current, captured, Some(&incomplete)),
                ArtifactEvidenceState::Stale
            );
        }
        Ok(())
    }
}
