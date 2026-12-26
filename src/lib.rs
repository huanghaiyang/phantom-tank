//! 幻影坦克图片生成器（Rust + 纯 CPU 实现）。
//!
//! - [`phantom`]：核心算法 —— 把「表图」「里图」合成一张带透明度的 PNG，
//!   白底看表图、黑底看里图。
//! - [`io`]：图片读写。

pub mod io;
pub mod phantom;

pub use phantom::{Generated, Mode, Options, Stats};