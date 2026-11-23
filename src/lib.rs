//! PetalStat: CPU Bloom (by David Carr) ported to Rust.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![deny(clippy::unreachable, clippy::todo, clippy::unimplemented)]

pub mod canvas;
pub mod cli;
pub mod color;
pub mod error;
pub mod fake;
pub mod geometry;
pub mod gpu;
pub mod host;
pub mod hud;
pub mod icon;
pub mod memlog;
pub mod offscreen;
pub mod platform;
pub mod render;
pub mod sampler;
pub mod sensors;
pub mod session;
pub mod settings;
pub mod snapshot;
pub mod text;
pub mod theme;
pub mod timing;
pub mod topology;

/// The application name shown in window titles and the HUD.
pub const APP_NAME: &str = "PetalStat";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_is_set() {
        assert_eq!(APP_NAME, "PetalStat");
    }
}
