use super::style::Style;

/// The code a view ends with when the GPU refused its work.
pub const GPU_FAULT: &str = "native_terminal_gpu";

/// The renderer of a system with no native view: none is ever made.
pub enum Shared {}

impl Shared {
    /// Refuses a renderer: this system has no native view. Inputs: the display's backing
    /// scale and the style. Output: `native_terminal_unsupported`.
    pub fn new(_scale: f32, _style: &Style) -> Result<Shared, &'static str> {
        Err("native_terminal_unsupported")
    }

    /// The cell size in the view's points. Output: none can be asked, as no renderer exists.
    pub fn cell_points(&self) -> (f64, f64) {
        match *self {}
    }

    /// Applies a style. Input: the style. Output: none can be asked, as no renderer exists.
    pub fn set_style(&mut self, _style: &Style) -> Result<(), &'static str> {
        match *self {}
    }
}
