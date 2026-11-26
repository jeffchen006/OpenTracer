//! Complete EVM opcode table (Frontier .. Osaka/Amsterdam, plus EOF opcodes).
//! Single source of truth for stack arity used by every other crate.

use serde::{Deserialize, Serialize};

/// EVM hard fork, in activation order (Ord = chronological).
/// See `crate::fork` for schedules and auto-detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Fork {
    Frontier,
    Homestead,
    TangerineWhistle,
    SpuriousDragon,
    Byzantium,
    Constantinople,
    Petersburg,
    Istanbul,
    MuirGlacier,
    Berlin,
    London,
    ArrowGlacier,
    GrayGlacier,
    /// The Merge.
    Paris,
    Shanghai,
    Cancun,
    Prague,
    /// Fusaka (execution layer: Osaka).
    Osaka,
    Amsterdam,
    /// EOF (EIP-7692): specified but not activated on mainnet (dropped from Osaka).
    Eof,
}

/// Static info for one opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OpInfo {
    pub byte: u8,
    pub name: &'static str,
    /// Items popped from the stack.
    pub inputs: u8,
    /// Items pushed to the stack.
    pub outputs: u8,
    /// Immediate bytes after the opcode (PUSHn = n; EOF ops vary).
    pub immediate: u8,
    pub fork: Fork,
    /// Ends execution of the current frame.
    pub terminates: bool,
}

macro_rules! op {
    ($b:expr, $n:expr, $i:expr, $o:expr, $f:ident) => {
        Some(OpInfo { byte: $b, name: $n, inputs: $i, outputs: $o, immediate: 0, fork: Fork::$f, terminates: false })
    };
    ($b:expr, $n:expr, $i:expr, $o:expr, $f:ident, imm $im:expr) => {
        Some(OpInfo { byte: $b, name: $n, inputs: $i, outputs: $o, immediate: $im, fork: Fork::$f, terminates: false })
    };
    ($b:expr, $n:expr, $i:expr, $o:expr, $f:ident, term) => {
        Some(OpInfo { byte: $b, name: $n, inputs: $i, outputs: $o, immediate: 0, fork: Fork::$f, terminates: true })
    };
}

const fn build_table() -> [Option<OpInfo>; 256] {
    let mut t: [Option<OpInfo>; 256] = [None; 256];
    t[0x00] = op!(0x00, "STOP", 0, 0, Frontier, term);
    t[0x01] = op!(0x01, "ADD", 2, 1, Frontier);
    t[0x02] = op!(0x02, "MUL", 2, 1, Frontier);
    t[0x03] = op!(0x03, "SUB", 2, 1, Frontier);
    t[0x04] = op!(0x04, "DIV", 2, 1, Frontier);
    t[0x05] = op!(0x05, "SDIV", 2, 1, Frontier);
    t[0x06] = op!(0x06, "MOD", 2, 1, Frontier);
    t[0x07] = op!(0x07, "SMOD", 2, 1, Frontier);
    t[0x08] = op!(0x08, "ADDMOD", 3, 1, Frontier);
    t[0x09] = op!(0x09, "MULMOD", 3, 1, Frontier);
    t[0x0a] = op!(0x0a, "EXP", 2, 1, Frontier);
    t[0x0b] = op!(0x0b, "SIGNEXTEND", 2, 1, Frontier);
    t[0x10] = op!(0x10, "LT", 2, 1, Frontier);
    t[0x11] = op!(0x11, "GT", 2, 1, Frontier);
    t[0x12] = op!(0x12, "SLT", 2, 1, Frontier);
    t[0x13] = op!(0x13, "SGT", 2, 1, Frontier);
    t[0x14] = op!(0x14, "EQ", 2, 1, Frontier);
    t[0x15] = op!(0x15, "ISZERO", 1, 1, Frontier);
    t[0x16] = op!(0x16, "AND", 2, 1, Frontier);
    t[0x17] = op!(0x17, "OR", 2, 1, Frontier);
    t[0x18] = op!(0x18, "XOR", 2, 1, Frontier);
    t[0x19] = op!(0x19, "NOT", 1, 1, Frontier);
    t[0x1a] = op!(0x1a, "BYTE", 2, 1, Frontier);
    t[0x1b] = op!(0x1b, "SHL", 2, 1, Constantinople);
    t[0x1c] = op!(0x1c, "SHR", 2, 1, Constantinople);
    t[0x1d] = op!(0x1d, "SAR", 2, 1, Constantinople);
    t[0x1e] = op!(0x1e, "CLZ", 1, 1, Osaka); // EIP-7939
    t[0x20] = op!(0x20, "KECCAK256", 2, 1, Frontier);
    t[0x30] = op!(0x30, "ADDRESS", 0, 1, Frontier);
    t[0x31] = op!(0x31, "BALANCE", 1, 1, Frontier);
    t[0x32] = op!(0x32, "ORIGIN", 0, 1, Frontier);
    t[0x33] = op!(0x33, "CALLER", 0, 1, Frontier);
    t[0x34] = op!(0x34, "CALLVALUE", 0, 1, Frontier);
    t[0x35] = op!(0x35, "CALLDATALOAD", 1, 1, Frontier);
    t[0x36] = op!(0x36, "CALLDATASIZE", 0, 1, Frontier);
    t[0x37] = op!(0x37, "CALLDATACOPY", 3, 0, Frontier);
    t[0x38] = op!(0x38, "CODESIZE", 0, 1, Frontier);
    t[0x39] = op!(0x39, "CODECOPY", 3, 0, Frontier);
    t[0x3a] = op!(0x3a, "GASPRICE", 0, 1, Frontier);
    t[0x3b] = op!(0x3b, "EXTCODESIZE", 1, 1, Frontier);
    t[0x3c] = op!(0x3c, "EXTCODECOPY", 4, 0, Frontier);
    t[0x3d] = op!(0x3d, "RETURNDATASIZE", 0, 1, Byzantium);
    t[0x3e] = op!(0x3e, "RETURNDATACOPY", 3, 0, Byzantium);
    t[0x3f] = op!(0x3f, "EXTCODEHASH", 1, 1, Constantinople);
    t[0x40] = op!(0x40, "BLOCKHASH", 1, 1, Frontier);
    t[0x41] = op!(0x41, "COINBASE", 0, 1, Frontier);
    t[0x42] = op!(0x42, "TIMESTAMP", 0, 1, Frontier);
    t[0x43] = op!(0x43, "NUMBER", 0, 1, Frontier);
    t[0x44] = op!(0x44, "PREVRANDAO", 0, 1, Frontier); // DIFFICULTY pre-Paris
    t[0x45] = op!(0x45, "GASLIMIT", 0, 1, Frontier);
    t[0x46] = op!(0x46, "CHAINID", 0, 1, Istanbul);
    t[0x47] = op!(0x47, "SELFBALANCE", 0, 1, Istanbul);
    t[0x48] = op!(0x48, "BASEFEE", 0, 1, London);
    t[0x49] = op!(0x49, "BLOBHASH", 1, 1, Cancun);
    t[0x4a] = op!(0x4a, "BLOBBASEFEE", 0, 1, Cancun);
    t[0x4b] = op!(0x4b, "SLOTNUM", 0, 1, Amsterdam); // EIP-7843
    t[0x50] = op!(0x50, "POP", 1, 0, Frontier);
    t[0x51] = op!(0x51, "MLOAD", 1, 1, Frontier);
    t[0x52] = op!(0x52, "MSTORE", 2, 0, Frontier);
    t[0x53] = op!(0x53, "MSTORE8", 2, 0, Frontier);
    t[0x54] = op!(0x54, "SLOAD", 1, 1, Frontier);
    t[0x55] = op!(0x55, "SSTORE", 2, 0, Frontier);
    t[0x56] = op!(0x56, "JUMP", 1, 0, Frontier);
    t[0x57] = op!(0x57, "JUMPI", 2, 0, Frontier);
    t[0x58] = op!(0x58, "PC", 0, 1, Frontier);
    t[0x59] = op!(0x59, "MSIZE", 0, 1, Frontier);
    t[0x5a] = op!(0x5a, "GAS", 0, 1, Frontier);
    t[0x5b] = op!(0x5b, "JUMPDEST", 0, 0, Frontier);
    t[0x5c] = op!(0x5c, "TLOAD", 1, 1, Cancun);
    t[0x5d] = op!(0x5d, "TSTORE", 2, 0, Cancun);
    t[0x5e] = op!(0x5e, "MCOPY", 3, 0, Cancun);
    t[0x5f] = op!(0x5f, "PUSH0", 0, 1, Shanghai);
    // PUSH1..PUSH32, DUP1..16, SWAP1..16 filled in loops below.
    t[0xa0] = op!(0xa0, "LOG0", 2, 0, Frontier);
    t[0xa1] = op!(0xa1, "LOG1", 3, 0, Frontier);
    t[0xa2] = op!(0xa2, "LOG2", 4, 0, Frontier);
    t[0xa3] = op!(0xa3, "LOG3", 5, 0, Frontier);
    t[0xa4] = op!(0xa4, "LOG4", 6, 0, Frontier);
    // EOF (EIP-7692, not activated). DUPN/SWAPN/EXCHANGE are legacy EIP-8024 (Amsterdam). DATALOADN, RJUMP*, CALLF etc. take immediates.
    t[0xd0] = op!(0xd0, "DATALOAD", 1, 1, Eof);
    t[0xd1] = op!(0xd1, "DATALOADN", 0, 1, Eof, imm 2);
    t[0xd2] = op!(0xd2, "DATASIZE", 0, 1, Eof);
    t[0xd3] = op!(0xd3, "DATACOPY", 3, 0, Eof);
    t[0xe0] = op!(0xe0, "RJUMP", 0, 0, Eof, imm 2);
    t[0xe1] = op!(0xe1, "RJUMPI", 1, 0, Eof, imm 2);
    t[0xe2] = op!(0xe2, "RJUMPV", 1, 0, Eof, imm 1); // variable-length table
    t[0xe3] = op!(0xe3, "CALLF", 0, 0, Eof, imm 2); // arity from type section
    t[0xe4] = op!(0xe4, "RETF", 0, 0, Eof);
    t[0xe5] = op!(0xe5, "JUMPF", 0, 0, Eof, imm 2);
    t[0xe6] = op!(0xe6, "DUPN", 0, 1, Amsterdam, imm 1); // real arity n+1 -> n+2
    t[0xe7] = op!(0xe7, "SWAPN", 0, 0, Amsterdam, imm 1);
    t[0xe8] = op!(0xe8, "EXCHANGE", 0, 0, Amsterdam, imm 1);
    t[0xec] = op!(0xec, "EOFCREATE", 4, 1, Eof, imm 1);
    t[0xee] = op!(0xee, "RETURNCONTRACT", 2, 0, Eof, imm 1);
    t[0xf0] = op!(0xf0, "CREATE", 3, 1, Frontier);
    t[0xf1] = op!(0xf1, "CALL", 7, 1, Frontier);
    t[0xf2] = op!(0xf2, "CALLCODE", 7, 1, Frontier);
    t[0xf3] = op!(0xf3, "RETURN", 2, 0, Frontier, term);
    t[0xf4] = op!(0xf4, "DELEGATECALL", 6, 1, Homestead);
    t[0xf5] = op!(0xf5, "CREATE2", 4, 1, Constantinople);
    t[0xf7] = op!(0xf7, "RETURNDATALOAD", 1, 1, Eof);
    t[0xf8] = op!(0xf8, "EXTCALL", 4, 1, Eof);
    t[0xf9] = op!(0xf9, "EXTDELEGATECALL", 3, 1, Eof);
    t[0xfa] = op!(0xfa, "STATICCALL", 6, 1, Byzantium);
    t[0xfb] = op!(0xfb, "EXTSTATICCALL", 3, 1, Eof);
    t[0xfd] = op!(0xfd, "REVERT", 2, 0, Byzantium, term);
    t[0xfe] = op!(0xfe, "INVALID", 0, 0, Frontier, term);
    t[0xff] = op!(0xff, "SELFDESTRUCT", 1, 0, Frontier, term);

    let mut i = 0;
    while i < 32 {
        let b = 0x60 + i as u8;
        t[b as usize] = Some(OpInfo { byte: b, name: PUSH_NAMES[i], inputs: 0, outputs: 1, immediate: (i + 1) as u8, fork: Fork::Frontier, terminates: false });
        i += 1;
    }
    let mut i = 0;
    while i < 16 {
        let b = 0x80 + i as u8;
        t[b as usize] = Some(OpInfo { byte: b, name: DUP_NAMES[i], inputs: (i + 1) as u8, outputs: (i + 2) as u8, immediate: 0, fork: Fork::Frontier, terminates: false });
        let b = 0x90 + i as u8;
        t[b as usize] = Some(OpInfo { byte: b, name: SWAP_NAMES[i], inputs: (i + 2) as u8, outputs: (i + 2) as u8, immediate: 0, fork: Fork::Frontier, terminates: false });
        i += 1;
    }
    t
}

const PUSH_NAMES: [&str; 32] = [
    "PUSH1", "PUSH2", "PUSH3", "PUSH4", "PUSH5", "PUSH6", "PUSH7", "PUSH8", "PUSH9", "PUSH10", "PUSH11",
    "PUSH12", "PUSH13", "PUSH14", "PUSH15", "PUSH16", "PUSH17", "PUSH18", "PUSH19", "PUSH20", "PUSH21",
    "PUSH22", "PUSH23", "PUSH24", "PUSH25", "PUSH26", "PUSH27", "PUSH28", "PUSH29", "PUSH30", "PUSH31", "PUSH32",
];
const DUP_NAMES: [&str; 16] = [
    "DUP1", "DUP2", "DUP3", "DUP4", "DUP5", "DUP6", "DUP7", "DUP8", "DUP9", "DUP10", "DUP11", "DUP12", "DUP13",
    "DUP14", "DUP15", "DUP16",
];
const SWAP_NAMES: [&str; 16] = [
    "SWAP1", "SWAP2", "SWAP3", "SWAP4", "SWAP5", "SWAP6", "SWAP7", "SWAP8", "SWAP9", "SWAP10", "SWAP11", "SWAP12",
    "SWAP13", "SWAP14", "SWAP15", "SWAP16",
];

pub static OPCODES: [Option<OpInfo>; 256] = build_table();

/// Look up by byte.
pub fn by_byte(b: u8) -> Option<&'static OpInfo> {
    OPCODES[b as usize].as_ref()
}

/// Look up by mnemonic as printed by geth/erigon/reth/anvil structLogs.
/// Accepts aliases: SHA3, DIFFICULTY, RANDOM, opcode 0x.. / "opcode 0x.. not defined".
pub fn by_name(name: &str) -> Option<&'static OpInfo> {
    let canon = match name {
        "SHA3" => "KECCAK256",
        "DIFFICULTY" | "RANDOM" => "PREVRANDAO",
        "SUICIDE" => "SELFDESTRUCT",
        n => n,
    };
    if let Some(info) = OPCODES.iter().flatten().find(|o| o.name == canon) {
        return Some(info);
    }
    // geth prints undefined bytes as "opcode 0xNN not defined" or "0xNN"
    let hex = canon.trim_start_matches("opcode ").split_whitespace().next()?;
    let b = u8::from_str_radix(hex.trim_start_matches("0x"), 16).ok()?;
    by_byte(b)
}

impl OpInfo {
    pub fn is_push(&self) -> bool { (0x5f..=0x7f).contains(&self.byte) }
    pub fn is_dup(&self) -> bool { (0x80..=0x8f).contains(&self.byte) }
    pub fn is_swap(&self) -> bool { (0x90..=0x9f).contains(&self.byte) }
    pub fn is_log(&self) -> bool { (0xa0..=0xa4).contains(&self.byte) }
    pub fn is_call(&self) -> bool { matches!(self.byte, 0xf1 | 0xf2 | 0xf4 | 0xfa | 0xf8 | 0xf9 | 0xfb) }
    pub fn is_create(&self) -> bool { matches!(self.byte, 0xf0 | 0xf5 | 0xec) }
    /// Opens a new call frame (depth + 1) when it succeeds into code.
    pub fn enters_frame(&self) -> bool { self.is_call() || self.is_create() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts() {
        let n = OPCODES.iter().flatten().count();
        assert!(n >= 165, "got {n}");
        for (i, o) in OPCODES.iter().enumerate() {
            if let Some(o) = o { assert_eq!(o.byte as usize, i) }
        }
        assert_eq!(by_name("SHA3").unwrap().byte, 0x20);
        assert_eq!(by_name("DUP16").unwrap().inputs, 16);
        assert_eq!(by_name("SWAP16").unwrap().inputs, 17);
        assert_eq!(by_name("opcode 0xfe not defined").unwrap().name, "INVALID");
    }
}
