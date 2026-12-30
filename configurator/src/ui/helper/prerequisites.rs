//! Version summaries stay compact; full tool output remains available on demand.
use dashboard_configurator::helper_client::prerequisite_summary;
use serde_json::Value;

use super::{ClassAttribute as _, CollectView as _, ElementChild as _, IntoView, component, view};

/// Return the Results view with `report` bound to this mount.
pub(super) fn results(report: Value) -> impl IntoView {
    // CLIPPY-LOCAL V225 — Results has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Results has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V226 — TypedBuilder emits an uninhabited missing-prop marker for Results.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Results"
    )]
    // CLIPPY-LOCAL V227 — Leptos rebinds the Results props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Results props while unpacking the generated builder"
    )]
    {
        #[component]
        /// Returns prerequisite summaries from `report`, rendering evidence as escaped text.
        /// Missing fields use explicit fallback labels; long evidence remains expandable.
        /// This presentation does not admit a build or prove installed-tool availability.
        fn Results(
            /// Helper prerequisite JSON whose checks were fetched by the connection adapter.
            report: Value
        ) -> impl IntoView {
            let rows = report
                .get("checks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let summary = prerequisite_summary(&report);
            // CLIPPY-LOCAL V054 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Results (3 tags)"
            )]
            {
                view! {
                        <details class="build-disclosure" open><summary>"Prerequisite results · installed tool versions"</summary>
                            <p>{summary}</p>
                            <div class="helper-checks">{rows.into_iter().map(|row| {
                                let id=row.get("id").and_then(Value::as_str).unwrap_or("check").replace('_'," ");
                                let status=row.get("status").and_then(Value::as_str).unwrap_or("unknown").to_owned();
                                let evidence=row.get("evidence").and_then(Value::as_str).unwrap_or("").to_owned();
                                let first=evidence.lines().next().unwrap_or("").chars().take(220).collect::<String>();
                                let setup=row.get("setup").and_then(Value::as_str).unwrap_or("").to_owned();
                                let full=evidence.len()>first.len();
                                // CLIPPY-LOCAL V055 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Results (4 tags)")]
                { view! {<div class=format!("helper-check {status}")><strong>{id}</strong><span>{status.replace('_'," ")}</span>
                                    <p>{first}</p>
                                    {full.then(||{
                // CLIPPY-LOCAL V056 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Results (2 tags)")]
                { view!{<details class="helper-evidence"><summary>"Full tool output"</summary><pre>{evidence}</pre></details>} }
                })}
                                    {(!setup.is_empty()).then(||{
                // CLIPPY-LOCAL V057 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Results (1 tag)")]
                { view!{<small>{setup}</small>} }
                })}
                                </div>} }
                            }).collect_view()}</div>
                        </details>
                    }
            }
        }

        view! { <Results report/> }
    }
}
