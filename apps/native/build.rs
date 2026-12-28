mod aurora;

fn main() {
    println!("cargo:rerun-if-changed=aurora.rs");
    aurora::bake();
    println!("cargo:rerun-if-changed=assets/textflow.svg");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let tree =
        resvg::usvg::Tree::from_data(include_bytes!("assets/textflow.svg"), &Default::default())
            .unwrap();
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    let header_size = 6 + sizes.len() * 16;
    for n in sizes {
        let mut pixels = tiny_skia::Pixmap::new(n, n).unwrap();
        let scale = n as f32 / 256.0;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixels.as_mut(),
        );
        let png = pixels.encode_png().unwrap();
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(((header_size + images.len()) as u32).to_le_bytes());
        images.extend(png);
    }
    ico.extend(images);
    let icon = dir.join("textflow.ico");
    fs::write(&icon, ico).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.replace('.', ",");
    let resource = dir.join("textflow.rc");
    let icon_path = icon.to_str().unwrap().replace('\\', "/");
    fs::write(
        &resource,
        format!(
            r#"
1 ICON "{icon_path}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004L
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
   BLOCK "040904B0"
   BEGIN
     VALUE "ProductName", "TextFlow Studio\0"
     VALUE "FileDescription", "TextFlow Studio\0"
     VALUE "CompanyName", "TextFlow Studio Developers\0"
     VALUE "OriginalFilename", "textflow-studio.exe\0"
     VALUE "FileVersion", "{version}\0"
     VALUE "ProductVersion", "{version}\0"
   END
 END
 BLOCK "VarFileInfo"
 BEGIN
   VALUE "Translation", 0x409,1200
 END
END"#
        ),
    )
    .unwrap();
    embed_resource::compile(resource, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
