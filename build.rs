fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=native/ocr_macos.m");

        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
        let obj_path = std::path::PathBuf::from(&out_dir).join("ocr_macos.o");
        let lib_path = std::path::PathBuf::from(&out_dir).join("libclipmind_ocr.a");

        let target = std::env::var("TARGET").unwrap_or_default();
        let arch = if target.starts_with("x86_64") {
            "x86_64"
        } else {
            "arm64"
        };

        let status = std::process::Command::new("clang")
            .args([
                "-c",
                "-fobjc-arc",
                "-O2",
                "-arch",
                arch,
                "native/ocr_macos.m",
                "-o",
            ])
            .arg(&obj_path)
            .status()
            .expect("Failed to invoke clang for Vision OCR");
        assert!(status.success(), "clang failed to compile native/ocr_macos.m");

        let ar_status = std::process::Command::new("ar")
            .args(["rcs"])
            .arg(&lib_path)
            .arg(&obj_path)
            .status()
            .expect("Failed to invoke ar for libclipmind_ocr.a");
        assert!(ar_status.success(), "ar failed to create libclipmind_ocr.a");

        println!("cargo:rustc-link-search=native={out_dir}");
        println!("cargo:rustc-link-lib=static=clipmind_ocr");
        println!("cargo:rustc-link-lib=framework=Vision");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
