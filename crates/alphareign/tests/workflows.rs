//! What the release workflow promises: nothing is published before the checks and tests of the same
//! commit have passed.

use serde_yaml::Value;

fn workflow(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows").join(name);
    serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The jobs `job` waits for, and what those wait for.
fn waits_for(jobs: &Value, job: &str) -> Vec<String> {
    let needs = match &jobs[job]["needs"] {
        Value::String(one) => vec![one.clone()],
        Value::Sequence(many) => many.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => vec![],
    };
    needs.iter().flat_map(|n| std::iter::once(n.clone()).chain(waits_for(jobs, n))).collect()
}

#[test]
fn a_release_is_published_only_after_the_checks_of_its_own_commit() {
    let release = workflow("release.yml");
    let jobs = &release["jobs"];
    // The step that makes the GitHub release, and the one that gives the image its names.
    let publishers: Vec<&str> = jobs
        .as_mapping()
        .unwrap()
        .iter()
        .filter(|(_, job)| {
            let text = serde_yaml::to_string(job).unwrap();
            text.contains("action-gh-release") || text.contains("imagetools create")
        })
        .filter_map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(publishers, ["release", "image"]);
    for job in publishers {
        let before = waits_for(jobs, job);
        let checked = before.iter().any(|b| jobs[b.as_str()]["uses"] == "./.github/workflows/ci.yml");
        assert!(checked, "{job} publishes without waiting for the checks: {before:?}");
        // A job that "always" runs would not care how the checks ended.
        assert!(jobs[job]["if"].is_null(), "{job} has a condition of its own");
    }

    let checks = workflow("ci.yml");
    assert!(checks["on"]["workflow_call"].is_mapping());
    let all = serde_yaml::to_string(&checks["jobs"]["check"]).unwrap()
        + &serde_yaml::to_string(&checks["jobs"]["web"]).unwrap();
    for step in
        ["cargo fmt --check", "cargo clippy --all-targets -- -D warnings", "cargo test", "npm test", "npx tsc -b"]
    {
        assert!(all.contains(step), "the checks lack `{step}`");
    }
}
