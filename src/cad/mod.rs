//! Native CAD assembly review and visual surface-diffing for IronVCS.
//!
//! Compares two revisions of a committed CAD bundle (`model.glb` + `review.json`
//! version 1) without invoking any external CAD kernel, browser, GPU driver, or
//! scripting runtime. Every check, triangle-set signature, orthographic
//! surface-diff PNG render, and trust-boundary Markdown comment rebuild runs in
//! pure Rust.
//!
//! - [`crate::cad::bundle`]: strict `review.json` v1 parser, identifier validation, and
//!   STEP/native `exchanges` reconciliation gate (`worst_bbox_mm <= 0.05`).
//! - [`crate::cad::glb`]: strict glTF 2.0 binary (`.glb`) parser, Z-up millimetre scene
//!   validation, `0.33 mm` solid-to-mesh bounding-box reconciliation, and
//!   order-independent SHA-256 triangle-set signatures.
//! - [`crate::cad::render`]: pure-Rust 2× supersampled orthographic surface-diff software
//!   rasterizer (coral former, teal revised, gray matched at `0.001 mm` display
//!   threshold), cylinder-wall topology verifier, assembly context x-ray view,
//!   24-viewpoint detail close-up search, and PNG encoder.
//! - [`crate::cad::review`]: assembly comparison engine, progressive manifest persistence
//!   (`comparison-failed` → `render-failed` → `complete`), and IronVCS commit
//!   tree extraction.
//! - [`crate::cad::comment`]: trust-boundary Markdown comment builder that reconstructs PR
//!   review comments strictly from a validated manifest.

pub mod bundle;
pub mod comment;
pub mod glb;
pub mod render;
pub mod review;
