fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let has_control = std::env::var_os("CARGO_FEATURE_CONTROL").is_some();

    if target_os == "windows" && target_env == "msvc" && !has_control {
        println!("cargo:rustc-link-arg-bin=nocturnvr=/SUBSYSTEM:WINDOWS");
        println!("cargo:rustc-link-arg-bin=nocturnvr=/ENTRY:WinMainCRTStartup");
        println!("cargo:rustc-link-arg-bin=nocturnvr=/NODEFAULTLIB");
        println!("cargo:rustc-link-lib=kernel32");
    } else if target_os == "linux" && !has_control {
        println!("cargo:rustc-link-lib=dl");
        println!("cargo:rustc-link-lib=c");
    }
}
