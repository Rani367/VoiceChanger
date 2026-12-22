//! Build script of `crates/app`: icon, version and manifest for voice-changer.exe. Does nothing for
//! other systems, and nothing when Windows is only checked from another computer, where Microsoft's
//! resource compiler is missing.

use std::path::Path;

fn main() {
    let packaging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging");
    for file in ["app.env", "windows/build.rs", "windows/app.manifest", "windows/app.ico"] {
        println!("cargo:rerun-if-changed={}", packaging.join(file).display());
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || !cfg!(windows) {
        return;
    }
    let env = std::fs::read_to_string(packaging.join("app.env")).expect("packaging/app.env");
    let value = |key: &str| {
        let line = env.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix("=\"")?.strip_suffix('"'));
        line.unwrap_or_else(|| panic!("packaging/app.env lacks {key}"))
    };
    let mut r = winresource::WindowsResource::new();
    r.set_icon(&packaging.join("windows/app.ico").to_string_lossy());
    r.set_manifest_file(&packaging.join("windows/app.manifest").to_string_lossy());
    // Windows shows the description as the program's name, for example in the Task Manager.
    r.set("FileDescription", value("NAME")).set("ProductName", value("NAME")).set("CompanyName", value("MAKER")).set("LegalCopyright", value("COPYRIGHT"));
    r.set("OriginalFilename", &format!("{}.exe", value("PROGRAM"))).set("InternalName", value("PROGRAM"));
    // Without its icon and manifest the program would be blurred and strange. Rather no program.
    r.compile_for(value("PROGRAM")).expect("the resource compiler of the Windows SDK");
}
