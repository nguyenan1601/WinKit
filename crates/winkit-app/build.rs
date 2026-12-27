use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let config = slint_build::CompilerConfiguration::new()
        .with_edition((1, 19))
        .with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config)?;

    println!("cargo:rerun-if-changed=assets/winkit.ico");
    println!("cargo:rerun-if-changed=assets/winkit.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/winkit.ico")
            .set_manifest_file("assets/winkit.manifest")
            // 0x042A: tiếng Việt.
            .set_language(0x042A)
            .set("ProductName", "WinKit")
            .set("FileDescription", "WinKit")
            .set("InternalName", "winkit")
            .set("OriginalFilename", "winkit.exe")
            .set("LegalCopyright", "GPL-3.0-only");
        // Chỉ gắn vào winkit.exe: gắn cho cả package thì các tệp test cũng mang theo tài nguyên.
        resource.compile_for("winkit")?;
    }
    Ok(())
}
