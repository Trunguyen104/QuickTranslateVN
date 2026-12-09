fn main() {
    #[cfg(target_os = "macos")]
    {
        // `ort-sys` prebuilt CoreML objects use `@available(...)`, which references
        // `___isPlatformVersionAtLeast` from Clang's `libclang_rt.osx.a`.
        if let Ok(out) = std::process::Command::new("xcrun")
            .args(["clang", "--print-resource-dir"])
            .output()
        {
            if out.status.success() {
                let res_dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !res_dir.is_empty() {
                    println!("cargo:rustc-link-search=native={res_dir}/lib/darwin");
                    println!("cargo:rustc-link-lib=clang_rt.osx");
                }
            }
        }
    }
}
