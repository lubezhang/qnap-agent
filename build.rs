fn main() {
    println!("cargo:rerun-if-env-changed=QNAP_AGENT_BUILD_VERSION");
    let raw = std::env::var("QNAP_AGENT_BUILD_VERSION").unwrap_or_default();
    let trimmed = raw.trim().trim_start_matches('v');
    let version = if trimmed.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        trimmed.to_string()
    };
    println!("cargo:rustc-env=APP_VERSION={version}");
}
