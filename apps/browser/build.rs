fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Layout and painting are recursive. Other systems give the main thread 8 MiB for its stack, but
    // the default on Windows is only 1 MiB.
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" {
        let arg = match var("CARGO_CFG_TARGET_ENV").as_str() {
            "msvc" => "/STACK:8388608",
            _ => "-Wl,--stack,8388608",
        };
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
