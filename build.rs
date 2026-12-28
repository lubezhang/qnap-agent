fn main() {
    println!("cargo:rerun-if-env-changed=QNAP_AGENT_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=QNAP_AGENT_GITHUB_REPO");

    let raw = std::env::var("QNAP_AGENT_BUILD_VERSION").unwrap_or_default();
    let trimmed = raw.trim().trim_start_matches('v');
    let version = if trimmed.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        trimmed.to_string()
    };
    println!("cargo:rustc-env=APP_VERSION={version}");

    let raw_repo = std::env::var("QNAP_AGENT_GITHUB_REPO").unwrap_or_default();
    let repo = if raw_repo.trim().is_empty() {
        "lubezhang/qnap-agent"
    } else {
        raw_repo.trim()
    };
    println!("cargo:rustc-env=APP_GITHUB_REPO={repo}");
}
