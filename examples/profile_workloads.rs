// Profiles every representative fixture and prints one JSON object per line.
// Useful for establishing and comparing performance baselines:
//
//   cargo run --release --example profile_workloads > baseline.jsonl

use rtsc::fixtures::representative_workloads;
use rtsc::telemetry::profile_compiler_pipeline_detailed;

fn main() {
    for fixture in representative_workloads() {
        let (metrics, _emitted, _diagnostics) =
            profile_compiler_pipeline_detailed(&fixture.source);
        let mut json = metrics.to_json();
        // Inject the workload name into the JSON object without extra dependencies.
        if json.ends_with('}') {
            json.pop();
            json.push_str(&format!(",\"workload\":\"{}\"}}", fixture.name));
        }
        println!("{}", json);
    }
}
