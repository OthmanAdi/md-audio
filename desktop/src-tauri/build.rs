fn main() {
    let target = std::env::var("TARGET").expect("build target");
    println!("cargo:rustc-env=MD_AUDIO_BUILD_TARGET={target}");
    tauri_build::build();
}
