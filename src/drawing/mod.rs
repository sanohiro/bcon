//! Geometric drawing utilities for special characters
//!
//! This module provides pixel-perfect rendering of:
//! - Box drawing characters (U+2500-U+257F)
//! - Powerline separators (U+E0B0-U+E0BF)
//! - Block elements (U+2580-U+259F) and Symbols for Legacy Computing
//! - Branch symbols for commit graphs (U+F5D0-U+F60D)
//!
//! These characters are rendered procedurally rather than from fonts
//! to ensure exact pixel alignment and seamless transitions.

pub mod blocks;
pub mod box_lines;
pub mod branch;
pub mod cell_mask;
pub mod geometry;
