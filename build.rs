use std::{env, path::PathBuf, process::Command};

fn main() {
    const ICON: &str = "assets/icons/Facet.icon";
    println!("cargo::rerun-if-changed={ICON}");
    println!("cargo::rerun-if-env-changed=DEVELOPER_DIR");

    // The ictool on xcrun's search path lacks Icon Composer's image export.
    let xcode = Command::new("xcode-select").arg("-p").output().unwrap();
    assert!(xcode.status.success(), "Select Xcode with xcode-select");
    let tool = PathBuf::from(String::from_utf8(xcode.stdout).unwrap().trim())
        .join("../Applications/Icon Composer.app/Contents/Executables/ictool");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    println!("cargo::rerun-if-changed=src/mesh.metal");
    let metal = Command::new("xcrun")
        .args([
            "-sdk",
            "macosx",
            "metal",
            "-mmacosx-version-min=12.0",
            "src/mesh.metal",
            "-o",
        ])
        .arg(out.join("mesh.metallib"))
        .status()
        .expect("Run the Xcode Metal compiler");
    assert!(
        metal.success(),
        "Failed to compile mesh.metal. Install the Metal toolchain with xcodebuild -downloadComponent MetalToolchain"
    );

    for rendition in ["Default", "Dark"] {
        let png = out.join(format!("{rendition}.png"));
        // Match the bundle icon's 206-point tile on a 256-point canvas at 2x.
        let export = Command::new(&tool)
            .args([
                ICON,
                "--export-image",
                "--platform",
                "macOS",
                "--rendition",
                rendition,
            ])
            .args([
                "--width",
                "412",
                "--height",
                "412",
                "--scale",
                "1",
                "--output-file",
            ])
            .arg(&png)
            .status()
            .expect("Select Xcode with Icon Composer installed");
        assert!(export.success(), "Failed to export the {rendition} icon");
        let pad = Command::new("sips")
            .args(["-p", "512", "512"])
            .arg(&png)
            .status()
            .unwrap();
        assert!(pad.success(), "Failed to pad the {rendition} icon");
    }
}
