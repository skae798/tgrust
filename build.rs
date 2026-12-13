fn main() {
    println!("cargo:rerun-if-changed=data/icons/hicolor/256x256/apps/io.github.skae798.tgrust.png");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/windows_alerts.c");
    let native = out.join("windows-alerts.o");
    let status = std::process::Command::new("gcc")
        .args([
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-c",
            "src/windows_alerts.c",
            "-o",
        ])
        .arg(&native)
        .status()
        .expect("Windows alerts require UCRT64 GCC");
    assert!(status.success(), "Windows alerts compilation failed");
    println!("cargo:rustc-link-arg={}", native.display());
    for lib in [
        "ole32", "uuid", "comctl32", "user32", "gdi32", "shell32", "winmm",
    ] {
        println!("cargo:rustc-link-arg=-l{lib}");
    }
    let png =
        std::fs::read(root.join("data/icons/hicolor/256x256/apps/io.github.skae798.tgrust.png"))
            .unwrap();
    // Windows accepts a PNG-compressed 256px image inside an ICO container.
    let mut icon = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    icon.extend_from_slice(&(png.len() as u32).to_le_bytes());
    icon.extend_from_slice(&22u32.to_le_bytes());
    icon.extend_from_slice(&png);
    let icon_path = out.join("tgrust.ico");
    std::fs::write(&icon_path, icon).unwrap();
    let resource = out.join("tgrust.rc");
    std::fs::write(
        &resource,
        format!(
            "1 ICON \"{}\"\n",
            icon_path.to_string_lossy().replace('\\', "/")
        ),
    )
    .unwrap();
    let object = out.join("tgrust-resource.o");
    let status = std::process::Command::new("windres")
        .args(["-i"])
        .arg(resource)
        .args(["-o"])
        .arg(&object)
        .args(["-O", "coff"])
        .status()
        .expect("Install MSYS2 UCRT64 binutils (windres)");
    assert!(status.success(), "Windows icon resource compilation failed");
    println!("cargo:rustc-link-arg={}", object.display());
}
