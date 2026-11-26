//! Error type. Python `sys.exit(...)` and uncaught Python exceptions both
//! become an `Err`; the text that Python printed before is already written.

use std::fmt;

/// Argument of Python `sys.exit(arg)`.
#[derive(Debug, Clone, PartialEq)]
pub enum ExitStatus {
    /// `sys.exit("message")`: Python prints the message to stderr, exit code 1.
    Msg(String),
    /// `sys.exit(0)` and other integer codes.
    Code(i64),
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ExitStatus::Msg(m) => f.write_str(m),
            ExitStatus::Code(c) => write!(f, "{c}"),
        }
    }
}

/// Error of an `infer*` port.
#[derive(Debug, thiserror::Error)]
pub enum InvError {
    /// Python `sys.exit(...)`.
    #[error("SystemExit: {0}")]
    Exit(ExitStatus),
    /// A Python exception that the original code does not catch
    /// (`kind` is the Python class name, e.g. `KeyError`).
    #[error("{kind}: {msg}")]
    Py { kind: &'static str, msg: String },
    /// Write error on the output stream.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Error from a `Services` implementation (network, cache, ...).
    #[error("service error: {0}")]
    Service(String),
}

impl InvError {
    /// Python class name (`SystemExit`, `KeyError`, ...).
    pub fn kind(&self) -> &str {
        match self {
            InvError::Exit(_) => "SystemExit",
            InvError::Py { kind, .. } => kind,
            InvError::Io(_) => "OSError",
            InvError::Service(_) => "ServiceError",
        }
    }
}

pub type Result<T> = std::result::Result<T, InvError>;

/// `sys.exit("msg")`.
pub fn exit(msg: impl Into<String>) -> InvError { InvError::Exit(ExitStatus::Msg(msg.into())) }
/// `sys.exit(code)`.
pub fn exit_code(code: i64) -> InvError { InvError::Exit(ExitStatus::Code(code)) }
pub(crate) fn py_err(kind: &'static str, msg: impl Into<String>) -> InvError { InvError::Py { kind, msg: msg.into() } }
pub(crate) fn type_error(msg: impl Into<String>) -> InvError { py_err("TypeError", msg) }
pub(crate) fn value_error(msg: impl Into<String>) -> InvError { py_err("ValueError", msg) }
pub(crate) fn index_error(msg: impl Into<String>) -> InvError { py_err("IndexError", msg) }
pub(crate) fn attribute_error(msg: impl Into<String>) -> InvError { py_err("AttributeError", msg) }
/// `NameError: name 'x' is not defined`.
pub fn name_error(name: &str) -> InvError { py_err("NameError", format!("name '{name}' is not defined")) }
/// `KeyError: key` (message is the key repr, like Python).
pub fn key_error(key_repr: impl Into<String>) -> InvError { py_err("KeyError", key_repr) }
