# Benchmark Methodology

Native performance claims require a controlled target and a native desktop session. The benchmark driver must report:

- Planner throughput.
- Native submission throughput.
- Target-consumption throughput.
- Dropped, duplicated, or reordered scalars.
- Activation-to-first-action latency.
- Observer-callback-to-last-submission cancellation latency.
- Trailing accepted actions after cancellation.
- Idle and active CPU, memory, startup, and long-run stability.

Use at least 100 latency runs and 30 expensive target-matrix runs. Report median, p95, p99, maximum, mean, and standard deviation. Preserve raw JSON artifacts without clipboard text or target titles.

The 50 ms cancellation requirement is measured from the backend observer callback to the final submitted native action. It is not claimed by unit tests alone.
