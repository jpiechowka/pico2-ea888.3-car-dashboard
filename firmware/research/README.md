# Experimental instruction proof

The complete producer is **unfinished**. For a production build, use the
Rust [practical image checks](../../docs/performance/memory-layout.md).
An observed stack frame, successful fixture or validated receipt cannot
establish full instruction coverage, exception safety or hardware readiness.

Run the experimental checker from the repository root with an unstripped
ELF, its explicit paired source context and a fresh output path.

```text
python -B firmware/research/check_memory_layout.py <capture>/pico2.elf --gate experimental-full --source-context <capture>/source-context.json --result-json <new-result.json>
```

The checker refuses an existing output and requires the explicit gate.
The current image path stops at the missing execution proof and writes no
success receipt. The tests supply missing analysis stages only in temporary
fixtures. They exercise source binding, the conditional schema 2 record,
the nested execution scope and its unresolved exception frontier.

The LLVM decoder fingerprints its local process supervisor. The source,
ELF, SRAM, flash lockout and named stack checks here are inputs to the
research contract. The stack regressions share frozen captures with the
Rust checker in [the fixture directory](../scripts/fixtures).
`proof_evidence.py` rechecks the historical record against paired inputs.
It cannot build firmware, publish a production manifest or authorize a flash.

Run the focused checks from `firmware/research` with Python 3.11 or newer.
Repeat with `-B -O` to exercise validation under optimized Python.

```text
python -B -m unittest test_image_fixture test_llvm_stack test_owned_process test_stack_budget test_validation_policy test_experimental_gate test_proof_evidence test_ordinary_result_migration test_config_stack.FirstBootSourceContract test_config_sources.SourcePhaseSnapshot test_phase_comparison test_startup_assembly
```

These regressions cover selected historical phases. They do not replay all
instruction graphs or qualify a current image.
