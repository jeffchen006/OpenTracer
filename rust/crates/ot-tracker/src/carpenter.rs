//! Port of `fetchPackage/StackCarpenter.py` (class `stackCarpener`), backed by
//! `ot_core::opcode` so every opcode (Cancun, Osaka/EOF, ...) is known.

use ot_core::by_name;

/// Python `stackCarpener`.
#[derive(Debug, Default, Clone, Copy)]
pub struct StackCarpenter;

impl StackCarpenter {
    pub fn new() -> Self { Self }
    /// Python `opcode2InputStackLength`: stack words needed by `opcode`.
    /// Unknown opcodes give 0 (Python calls `sys.exit`).
    pub fn opcode2_input_stack_length(&self, opcode: &str) -> usize {
        by_name(opcode).map(|o| o.inputs as usize).unwrap_or(0)
    }
    /// Python `opcode2OutputStackLength`: stack words after `opcode`.
    /// Unknown opcodes give 0 (Python calls `sys.exit`).
    pub fn opcode2_output_stack_length(&self, opcode: &str) -> usize {
        by_name(opcode).map(|o| o.outputs as usize).unwrap_or(0)
    }
}
