fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        println!("cargo:rerun-if-changed=src/extra/mac.m");
        println!("cargo:rerun-if-changed=src/notes/mac.m");
        cc::Build::new().file("src/extra/mac.m").flag("-fobjc-arc").compile("extra");
        cc::Build::new().file("src/notes/mac.m").flag("-fobjc-arc").compile("notes");
        for framework in ["CoreAudio", "CoreGraphics", "CoreMedia", "CoreVideo", "Foundation", "VideoToolbox"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        // Weak: mDesk still has to start on a macOS without them.
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit,-weak_framework,UserNotifications");
    }
    tauri_build::build()
}
