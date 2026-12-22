//! Black out given boxes in many slides, for the PHI workflow's test
//! (`e2e/phi-pilot`): `blackout_eval JOBS.jsonl`, one
//! `{"src": .., "dst": .., "redact": [[left, top, right, bottom], ..]}` per
//! line in level-0 pixels. Prints one JSON line per slide: the copy's report,
//! or the error.
use std::path::Path;

use patina_core::review_sheet::CopyPlan;

#[derive(serde::Deserialize)]
struct Job {
    src: String,
    dst: String,
    redact: Vec<[f64; 4]>,
}

fn main() {
    let jobs = std::env::args()
        .nth(1)
        .expect("usage: blackout_eval JOBS.jsonl");
    let rules = patina_phi::Rules::default_rules();
    for line in std::fs::read_to_string(jobs)
        .expect("the jobs file")
        .lines()
    {
        let job: Job = serde_json::from_str(line).expect("a job");
        let plan = CopyPlan {
            redact: job.redact,
            ..Default::default()
        };
        let out =
            match patina_phi::deid::copy(Path::new(&job.src), Path::new(&job.dst), &plan, &rules) {
                Ok(r) => serde_json::json!({"dst": job.dst, "ok": true, "report": r}),
                Err(e) => serde_json::json!({"dst": job.dst, "ok": false, "error": e}),
            };
        println!("{out}");
    }
}
