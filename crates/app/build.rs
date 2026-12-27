use std::error::Error;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
</assembly>"#;

fn main() -> Result<(), Box<dyn Error>> {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/main.slint", config)?;

    // The app name lives in one constant in the core crate; read it from there.
    let core = "../core/src/lib.rs";
    println!("cargo:rerun-if-changed={core}");
    println!("cargo:rerun-if-changed=ui/icon.ico");
    let source = std::fs::read_to_string(core)?;
    let name = source
        .split_once("APP_NAME: &str = \"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .ok_or("APP_NAME not found")?
        .0;
    // Windows loads the libraries the exe names from System32 only, never from the folder of the exe.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // That does not cover what these load in turn: opengl32 brings GLU32. So they wait until main has
    // called lock_search_paths, which does.
    for dll in ["opengl32", "uxtheme", "dwmapi", "dwrite", "mmdevapi", "uiautomationcore"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}.dll");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    winresource::WindowsResource::new()
        .set_icon("ui/icon.ico")
        .set("ProductName", name)
        .set("FileDescription", name)
        .set_manifest(MANIFEST)
        .compile()?;
    Ok(())
}
