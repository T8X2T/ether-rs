pub mod bridge;
pub mod config;
pub mod formats;
#[cfg(target_arch = "xtensa")]
pub mod manager;
pub mod viewer;

#[cfg(test)]
mod tests;

pub use bridge::*;
pub use config::*;
pub use formats::*;
#[cfg(target_arch = "xtensa")]
pub use manager::*;
pub use viewer::*;

/// Validates that every segment of an SD directory path is a safe FAT 8.3 name
/// (rejecting `.`, `..`, control characters, quotes, backslashes, and oversized segments).
pub fn is_safe_sd_path(path: &str) -> bool {
    if path.is_empty() || !path.starts_with('/') {
        return false;
    }
    if path
        .bytes()
        .any(|b| b < 0x20 || b == 0x7F || b == b'\\' || b == b'"')
    {
        return false;
    }
    path.split('/')
        .filter(|s| !s.is_empty())
        .all(crate::storage::sd_browser::is_valid_fat_name)
}

