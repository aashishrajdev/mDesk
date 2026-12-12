plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val ndk = "28.2.13676358"

android {
    namespace = "dev.mdesk"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    ndkVersion = ndk
    defaultConfig {
        applicationId = "dev.mdesk"
        minSdk = 29
        targetSdk = 37
        versionCode = 3
        versionName = "0.3.0"
        // shortcut: 64-bit ARM only, which is every phone of the last years; add x86_64 for emulators.
        ndk { abiFilters += "arm64-v8a" }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // shortcut: this computer's debug key; make a real one before giving the app to others (Task 28).
            signingConfig = signingConfigs.getByName("debug")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.activity:activity-compose:1.13.0")
}

// The mDesk core, built by cargo for the phone.
val target = "aarch64-linux-android"
val repo = rootDir.resolve("../..")
val cargo = tasks.register<Exec>("cargo") {
    val sdk = androidComponents.sdkComponents.sdkDirectory.get().asFile
    val host = if (System.getProperty("os.name").startsWith("Mac")) "darwin-x86_64" else "linux-x86_64"
    val bin = sdk.resolve("ndk/$ndk/toolchains/llvm/prebuilt/$host/bin")
    val clang = bin.resolve("aarch64-linux-android29-clang").path
    environment("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", clang)
    environment("CC_aarch64_linux_android", clang)
    environment("AR_aarch64_linux_android", bin.resolve("llvm-ar").path)
    // Error messages name source files. Without this, the app would carry the builder's home folder.
    environment("RUSTFLAGS", "--remap-path-prefix=${System.getProperty("user.home")}=~")
    workingDir = repo
    // Android Studio doesn't have it on its path.
    val installed = File(System.getProperty("user.home"), ".cargo/bin/cargo")
    commandLine(
        if (installed.exists()) installed.path else "cargo",
        "rustc", "--release", "--package", "mdesk-phone", "--lib", "--crate-type", "cdylib", "--target", target,
    )
}
val nativeLibs = tasks.register<Sync>("nativeLibs") {
    dependsOn(cargo)
    from(repo.resolve("target/$target/release/libmdesk_phone.so"))
    into(layout.buildDirectory.dir("native/arm64-v8a"))
}
android.sourceSets["main"].jniLibs.directories.add(layout.buildDirectory.dir("native").get().asFile.path)
tasks.named("preBuild") { dependsOn(nativeLibs) }
