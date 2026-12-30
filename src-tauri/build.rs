//! Generate the small equalizer tray glyph in the build directory.
fn main() {
    let mut ico = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 104, 4, 0, 0, 22, 0, 0, 0];
    for n in [40u32, 16, 32, 0x00200001, 0, 1024, 0, 0, 0, 0] {
        ico.extend(n.to_le_bytes());
    }
    for y in 0..16 {
        for x in 0..16 {
            let lit =
                ((2..5).contains(&x) && y < 9) ||
                ((7..10).contains(&x) && y < 14) ||
                ((12..15).contains(&x) && y < 6);
            ico.extend(if lit { [120, 239, 110, 255] } else { [36, 27, 22, 255] });
        }
    }
    ico.extend([0; 64]);
    std::fs::create_dir_all("target").unwrap();
    std::fs::write("target/eqapo.ico", ico).unwrap();
    tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(tauri_build::AppManifest::new().commands(&["ui_ipc"]))
        )
        .expect("Tauri build failed");
}
