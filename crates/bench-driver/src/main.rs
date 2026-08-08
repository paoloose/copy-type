use std::{env, time::Instant};

use serde::Serialize;
use typing_copypaste_text_plan::{OverrideRule, compile};

#[derive(Serialize)]
struct BenchmarkResult {
    input_scalars: usize,
    action_count: usize,
    elapsed_nanos: u128,
}

fn main() {
    let scalar_count = env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(10_000);
    let input = "x".repeat(scalar_count);
    let started = Instant::now();
    let plan = compile(&input, &OverrideRule::defaults()).expect("benchmark input is valid");
    let result = BenchmarkResult {
        input_scalars: plan.source().scalar_count(),
        action_count: plan.actions().len(),
        elapsed_nanos: started.elapsed().as_nanos(),
    };
    println!(
        "{}",
        serde_json::to_string(&result).expect("benchmark result serializes")
    );
}
