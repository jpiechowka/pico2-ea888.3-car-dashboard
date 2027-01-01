# Matched host timing results

[Methods, interpretation and limitations](firmware-pass.md#matched-timing-evidence)

Windows x64, pinned nightly-2026-12-27. Each row is the median of 30
Criterion samples in nanoseconds per operation. Lower times are faster.
The 20% review threshold is unchanged. Baseline `ce2e7fe8`, final `935f7725`.
Use the [capture policy](benchmark-policy.md) with the same runner ID on the
same machine at both revisions. The exact filter follows.

```text
^(damage/|framebuffer/clear_full|acquisition/|views/(default|wide|Circular_default|Horizontal_default|Vertical_default)_|advanced/|rules/|logging/|mini_graph/|scene_transition/.*(popup|overlay)|orientation/)
```

| Fixture | Before ns | After ns | Change | Result |
|---|---:|---:|---:|---|
| acquisition_batch_and_snapshot | 1221.928 | 1257.378 | +2.90% | pass |
| acquisition_typed_sample_and_snapshot | 494.377 | 538.098 | +8.84% | pass |
| acquisition_watch_copy_roundtrip | 442.365 | 461.757 | +4.38% | pass |
| advanced_0_warnings_0_peaks_ingest | 1557.591 | 1013.751 | -34.92% | pass |
| advanced_0_warnings_64_peaks_ingest | 1274.248 | 1178.588 | -7.51% | pass |
| advanced_64_warnings_0_peaks_ingest | 2826.354 | 2645.896 | -6.38% | pass |
| advanced_8_warnings_0_peaks_ingest | 1588.701 | 1348.209 | -15.14% | pass |
| advanced_all64_warning_cycle_cycleone | 129437.277 | 132381.818 | +2.27% | pass |
| advanced_all64_warning_cycle_listthree | 69030.421 | 50130.580 | -27.38% | pass |
| advanced_circular_eight_smoothed_three_bands_moving | 504040.828 | 335543.435 | -33.43% | pass |
| advanced_circular_eight_smoothed_three_bands_subpixel | 16078.045 | 12336.553 | -23.27% | pass |
| advanced_graph_reconstructed_preview | 298701.501 | 239364.013 | -19.87% | pass |
| advanced_graph_retained_static | 7061.529 | 6876.591 | -2.62% | pass |
| advanced_history_one_day_gap | 91.558 | 58.089 | -36.56% | pass |
| advanced_horizontal_eight_smoothed_three_bands_moving | 241363.228 | 161205.903 | -33.21% | pass |
| advanced_horizontal_eight_smoothed_three_bands_subpixel | 16783.086 | 13519.597 | -19.45% | pass |
| damage_dense | 689.425 | 785.082 | +13.87% | pass |
| damage_digit_width_with_ranges | 6939.976 | 7635.532 | +10.02% | pass |
| damage_disjoint_full_fallback_with_ranges | 6884.980 | 7823.037 | +13.62% | pass |
| damage_disjoint_sparse_cells_with_ranges | 7672.726 | 8463.927 | +10.31% | pass |
| damage_first_byte | 6952.563 | 7057.715 | +1.51% | pass |
| damage_last_byte | 6834.692 | 6914.433 | +1.17% | pass |
| damage_last_byte_each_band | 7143.089 | 8006.254 | +12.08% | pass |
| damage_one_cell | 6410.476 | 7182.009 | +12.04% | pass |
| damage_one_digit_with_ranges | 7357.393 | 7141.595 | -2.93% | pass |
| damage_popup_removal_with_ranges | 6951.494 | 6370.957 | -8.35% | pass |
| damage_stationary | 7195.604 | 6965.809 | -3.19% | pass |
| framebuffer/clear_full | 4327.685 | 4308.196 | -0.45% | pass |
| logging_full_page | 116321.846 | 105577.683 | -9.24% | pass |
| logging_full_page_hinted | 118381.612 | 110077.659 | -7.01% | pass |
| logging_insert_and_snapshot | 315.977 | 294.851 | -6.69% | pass |
| mini_graph_60_samples_constant | 3397.884 | 3187.340 | -6.20% | pass |
| mini_graph_60_samples_newest_impulse | 3874.704 | 3877.500 | +0.07% | pass |
| orientation/landscape_full | 269111.492 | 232504.855 | -13.60% | pass |
| orientation/landscape_one_cell | 38475.950 | 27542.306 | -28.42% | pass |
| orientation/landscape_retained_idle | 10302.239 | 7892.311 | -23.39% | pass |
| orientation/portrait_full | 168665.330 | 147358.583 | -12.63% | pass |
| orientation/portrait_one_cell | 20048.362 | 16824.498 | -16.08% | pass |
| orientation/portrait_retained_idle | 8550.319 | 7860.065 | -8.07% | pass |
| rules_64_ingest_eight_channels | 3488.729 | 2694.992 | -22.75% | pass |
| rules_64_snapshot_copy | 430.957 | 488.978 | +13.46% | pass |
| rules_64_warning_page | 2355.958 | 2300.691 | -2.35% | pass |
| views_circular_default_full | 291768.552 | 140813.349 | -51.74% | pass |
| views_circular_default_retained_moving | 234114.327 | 133571.393 | -42.95% | pass |
| views_circular_default_retained_stationary | 3501.700 | 3512.051 | +0.30% | pass |
| views_default_full | 292710.417 | 200082.584 | -31.64% | pass |
| views_default_retained_stationary | 7741.932 | 5985.090 | -22.69% | pass |
| views_horizontal_default_full | 127339.972 | 98201.447 | -22.88% | pass |
| views_horizontal_default_retained_moving | 119688.925 | 90132.109 | -24.69% | pass |
| views_horizontal_default_retained_stationary | 4561.379 | 2895.346 | -36.52% | pass |
| views_vertical_default_full | 129346.860 | 106901.570 | -17.35% | pass |
| views_vertical_default_retained_moving | 118572.904 | 93364.247 | -21.26% | pass |
| views_vertical_default_retained_stationary | 3563.473 | 3430.400 | -3.73% | pass |
| views_wide_full | 133713.774 | 87154.540 | -34.82% | pass |
| views_wide_retained_stationary | 2359.456 | 2012.607 | -14.70% | pass |
