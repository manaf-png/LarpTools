use std::io;

/// What went wrong and what to do next, in plain words. `details` is raw tool output.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("Cancelled.")]
    Cancelled,
    #[error("{message}")]
    Failed { message: String, details: String },
    #[error("This PDF is protected. Enter its password next to the file name and try again.")]
    PasswordNeeded,
    #[error("That password is not right for this PDF. Check it and try again.")]
    WrongPassword,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Failed { message: message.into(), details: String::new() }
    }

    pub fn with(message: impl Into<String>, details: impl ToString) -> Self {
        Self::Failed { message: message.into(), details: details.to_string() }
    }

    pub fn details(&self) -> &str {
        match self {
            Self::Failed { details, .. } => details,
            _ => "",
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        let message = match e.kind() {
            io::ErrorKind::NotFound => {
                "The file or folder is no longer there. Check that it was not moved or renamed."
            }
            io::ErrorKind::PermissionDenied => {
                "Windows did not allow access. Close other apps using the file, or pick another output folder."
            }
            io::ErrorKind::StorageFull => "The disk is full. Free some space and try again.",
            _ => "The file could not be read or written. Check the disk and try again.",
        };
        Self::with(message, e)
    }
}

impl From<crate::win::WinError> for Error {
    fn from(e: crate::win::WinError) -> Self {
        Self::with("Windows could not complete this step. Try again.", e)
    }
}
