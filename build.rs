use std::env;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_board_feature)");
    println!("cargo:rustc-check-cfg=cfg(multiple_board_features)");

    let selected = env::vars()
        .filter(|(name, _)| name.starts_with("CARGO_FEATURE_BOARD_"))
        .count();

    if selected == 1 {
        println!("cargo:rustc-cfg=has_board_feature");
    }
    if selected > 1 {
        println!("cargo:rustc-cfg=multiple_board_features");
    }
}
