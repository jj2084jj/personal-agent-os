use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=ios/village_overlay.m");
    println!("cargo:rerun-if-env-changed=PAO_VILLAGE_URL");
    println!("cargo:rerun-if-env-changed=PAO_INVITE");
    println!("cargo:rerun-if-env-changed=PAO_WORKSPACE");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }

    let target = env::var("TARGET").unwrap_or_default();
    let is_sim = target.contains("sim") || target.starts_with("x86_64-");
    let sdk = if is_sim { "iphonesimulator" } else { "iphoneos" };
    let arch = if target.starts_with("x86_64-") { "x86_64" } else { "arm64" };
    let min_ver = env::var("IPHONEOS_DEPLOYMENT_TARGET").unwrap_or_else(|_| "16.0".to_string());
    let min_flag = if is_sim {
        format!("-mios-simulator-version-min={min_ver}")
    } else {
        format!("-miphoneos-version-min={min_ver}")
    };

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-path"])
        .output()
        .expect("failed to run xcrun --show-sdk-path");
    assert!(
        sdk_out.status.success(),
        "xcrun --sdk {sdk} --show-sdk-path failed: {}",
        String::from_utf8_lossy(&sdk_out.stderr)
    );
    let sdk_path = String::from_utf8_lossy(&sdk_out.stdout).trim().to_string();

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj_path = out_dir.join("village_overlay.o");
    let lib_path = out_dir.join("libvillage_overlay.a");

    let clang_status = Command::new("xcrun")
        .args([
            "--sdk",
            sdk,
            "clang",
            "-c",
            "-fobjc-arc",
            "-fmodules",
            "-arch",
            arch,
            "-isysroot",
            &sdk_path,
            &min_flag,
            "-O2",
            "-o",
        ])
        .arg(&obj_path)
        .arg("ios/village_overlay.m")
        .status()
        .expect("failed to invoke xcrun clang for village_overlay.m");
    assert!(clang_status.success(), "clang failed compiling ios/village_overlay.m");

    let ar_status = Command::new("xcrun")
        .args(["--sdk", sdk, "ar", "rcs"])
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .expect("failed to invoke xcrun ar for libvillage_overlay.a");
    assert!(ar_status.success(), "ar failed archiving libvillage_overlay.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=village_overlay");
    println!("cargo:rustc-link-lib=framework=UIKit");
    println!("cargo:rustc-link-lib=framework=WebKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
