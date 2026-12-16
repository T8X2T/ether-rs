pub mod api;

#[cfg(all(not(has_board_feature), not(multiple_board_features)))]
compile_error!("select exactly one board feature");

#[cfg(multiple_board_features)]
compile_error!("multiple board features are enabled");

#[cfg(all(
    feature = "board-t-embed-cc1101",
    not(feature = "board-minimal-esp32s3")
))]
pub mod t_embed_cc1101;

#[cfg(all(
    feature = "board-minimal-esp32s3",
    not(feature = "board-t-embed-cc1101")
))]
pub mod minimal_esp32s3;

#[cfg(all(
    feature = "board-t-embed-cc1101",
    not(feature = "board-minimal-esp32s3")
))]
pub use t_embed_cc1101 as active_board;

#[cfg(all(
    feature = "board-minimal-esp32s3",
    not(feature = "board-t-embed-cc1101")
))]
pub use minimal_esp32s3 as active_board;

#[cfg(all(
    feature = "board-t-embed-cc1101",
    not(feature = "board-minimal-esp32s3")
))]
pub use active_board as board;
#[cfg(all(
    feature = "board-t-embed-cc1101",
    not(feature = "board-minimal-esp32s3")
))]
#[allow(unused_imports)]
pub use active_board as active;

#[cfg(all(
    feature = "board-minimal-esp32s3",
    not(feature = "board-t-embed-cc1101")
))]
pub use active_board as board;
#[cfg(all(
    feature = "board-minimal-esp32s3",
    not(feature = "board-t-embed-cc1101")
))]
#[allow(unused_imports)]
pub use active_board as active;
