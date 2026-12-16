pub mod api;

#[cfg(not(has_board_feature))]
compile_error!("select exactly one board feature");

#[cfg(multiple_board_features)]
compile_error!("multiple board features are enabled");

#[cfg(feature = "board-t-embed-cc1101")]
pub mod t_embed_cc1101;

#[cfg(feature = "board-t-embed-cc1101")]
pub use t_embed_cc1101 as active_board;

#[cfg(feature = "board-t-embed-cc1101")]
pub use active_board as board;
#[cfg(feature = "board-t-embed-cc1101")]
pub use active_board as active;
