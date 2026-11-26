use std::path::PathBuf;

use sendling_connections::ConnectionError;

#[derive(Debug, thiserror::Error)]
pub enum ShareError {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error("cannot decode a sharing frame")]
    Decode(#[source] sendling_proto::prost::DecodeError),
    #[error("expected {expected}, got {actual}")]
    UnexpectedFrame {
        expected: &'static str,
        actual: String,
    },
    #[error("no {0} from the peer in time")]
    Timeout(&'static str),
    #[error("the peer disconnected before the transfer finished")]
    Disconnected,
    #[error("the peer canceled the transfer")]
    Canceled,
    #[error("the transfer was canceled here")]
    CanceledLocally,
    #[error("not enough space: the share needs {needed} bytes, {available} are free")]
    NotEnoughSpace { needed: u64, available: u64 },
    #[error("cannot read the free space of {path}")]
    FreeSpace {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot create {path}")]
    CreateFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path}")]
    WriteFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot read {path}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
