// Embeds the app icon, the file details (name, version, licence) and the manifest into the Windows executables.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets/echo-ring.ico");
    println!("cargo:rerun-if-changed=assets/echo-ring.manifest");
    let var = |n: &str| std::env::var(n).unwrap();
    let path = |f: &str| Path::new(&var("CARGO_MANIFEST_DIR")).join("assets").join(f).display().to_string().replace('\\', "/");
    let version = var("CARGO_PKG_VERSION");
    let numbers = format!("{},{},{},0", var("CARGO_PKG_VERSION_MAJOR"), var("CARGO_PKG_VERSION_MINOR"), var("CARGO_PKG_VERSION_PATCH"));
    let rc = format!(
        r#"1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Echo Ring"
      VALUE "ProductName", "Echo Ring"
      VALUE "FileDescription", "Echo Ring soundboard"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "InternalName", "EchoRing"
      VALUE "OriginalFilename", "EchoRing.exe"
      VALUE "LegalCopyright", "Echo Ring contributors. GNU GPL, version 3."
      VALUE "Comments", "{url}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = path("echo-ring.ico"),
        manifest = path("echo-ring.manifest"),
        url = var("CARGO_PKG_REPOSITORY"),
    );
    let file = Path::new(&var("OUT_DIR")).join("echo-ring.rc");
    std::fs::write(&file, rc).unwrap();
    embed_resource::compile(&file, embed_resource::NONE).manifest_required().unwrap();
}
