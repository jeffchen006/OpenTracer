//! ot-viz: EVM trace visualizers.
//!
//! * Text renderers byte-identical to Python `parserPackage/traceTree.py`
//!   ([`visualize`], [`visualize_ase`], [`visualize_ase_decoded`],
//!   [`simple_visualize`] and their `render_*` equivalents).
//! * [`render_ansi`]: colored terminal tree.
//! * [`render_html`]: single offline HTML file (call tree, gas icicle,
//!   storage/log panels, virtualized opcode stepper for 1M+ steps).

pub mod html;
pub mod pyrepr;
pub mod text;

pub use html::{render_html, render_html_env};
pub use text::{
    render_ansi, render_ansi_env, env_badge, render_raw, render_simple, render_text, simple_visualize, visualize, visualize_ase,
    visualize_ase_decoded,
};
