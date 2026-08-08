use std::io::{self, Read};

use typing_copypaste_test_target::TargetLog;

fn main() -> io::Result<()> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let mut target = TargetLog::default();
    for scalar in input.chars() {
        target.record_text(scalar);
    }
    println!(
        "{}",
        serde_json::to_string(&target).map_err(io::Error::other)?
    );
    Ok(())
}
