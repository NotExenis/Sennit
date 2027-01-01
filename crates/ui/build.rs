//! Compiles the grammars in `grammars/`. On Windows also: embed the icon and the version information into the executable. The application
//! manifest (DPI awareness, modern controls) is already embedded by gpui; adding a second one
//! fails the link with CVT1100 (duplicate MANIFEST resource), so it is deliberately not here.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    build_grammar("antt");
    build_grammar("blood");
    println!("cargo:rerun-if-changed=windows/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Windows gives the main thread 1 MB of stack, the other systems 8. Deeply nested layouts, as
    // a program in a pane may send them, need more than 1.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default())
        .join("windows");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut nums: Vec<String> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.chars().filter(char::is_ascii_digit).collect::<String>())
        .map(|p| if p.is_empty() { "0".into() } else { p })
        .collect();
    nums.resize(3, "0".into());
    let (a, b, c) = (&nums[0], &nums[1], &nums[2]);
    // rc wants forward slashes or escaped backslashes in paths.
    let path = |f: &str| dir.join(f).to_string_lossy().replace('\\', "/");
    let rc = format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "Native code editor with a built-in AI chat"
      VALUE "ProductName", "Sennit"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "sennit.exe"
      VALUE "LegalCopyright", "MIT OR Apache-2.0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = path("app.ico"),
    );
    let rc_path = out.join("app.rc");
    std::fs::write(&rc_path, rc).expect("write app.rc");
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .expect("embed the Windows resources");
}

fn build_grammar(name: &str) {
    let dir = std::path::Path::new("grammars").join(name);
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut c = cc::Build::new();
    c.std("c11").include(&dir).warnings(false);
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        c.flag("-utf-8");
    }
    c.file(dir.join("parser.c")).file(dir.join("scanner.c"));
    c.compile(&format!("tree-sitter-{name}"));
}
