#[test]
fn release_publication_stops_after_a_failed_step() {
    let workflow: yaml_serde::Value =
        yaml_serde::from_str(include_str!("../../.github/workflows/release-rust.yml")).unwrap();
    let release = &workflow["jobs"]["release"];
    let steps = release["steps"].as_sequence().unwrap();
    let start = steps
        .iter()
        .position(|step| step["name"].as_str() == Some("Publish GitHub Release assets"))
        .expect("GitHub release step");

    for name in [
        "Publish GitHub Release assets",
        "Stage bundled binaries for npm wrapper",
        "Publish npm wrapper",
        "Publish npm wrapper to GitHub Packages",
        "Update Homebrew tap (optional)",
    ] {
        assert!(
            steps[start..]
                .iter()
                .any(|step| step["name"].as_str() == Some(name)),
            "missing release step: {name}"
        );
    }

    for step in &steps[start..] {
        let condition = step["if"].as_str();
        assert!(
            matches!(
                condition,
                None | Some("success()") | Some("${{ success() }}")
            ),
            "release step {step:?} must run only after preceding steps succeed"
        );
        assert!(
            step["continue-on-error"].is_null()
                || step["continue-on-error"].as_bool() == Some(false),
            "release publication must not ignore errors"
        );
    }
}
