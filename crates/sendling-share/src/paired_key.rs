//! The paired-key step. With a Google account each side signs the auth
//! token with its private certificate so contacts can be verified; without
//! one Quick Share sends random bytes of the right sizes and both sides
//! answer `UNABLE`, which the UI shows as "unverified, check the PIN".

use std::time::Duration;

use sendling_connections::{Connection, ConnectionHandle};
use sendling_proto::sharing::{
    PairedKeyEncryptionFrame, PairedKeyResultFrame, paired_key_result_frame, v1_frame::FrameType,
};
use sendling_proto::sharing_enums::OsType;

use crate::{ShareError, frames};

/// Size of a random stand-in signature (`kNearbyShareNumBytesRandomSignature`).
const RANDOM_SIGNATURE_LEN: usize = 72;
/// Size of a random stand-in secret id hash.
const SECRET_ID_HASH_LEN: usize = 6;
/// Nearby's `kReadFramesTimeout`.
const READ_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) async fn exchange(
    connection: &mut Connection,
    handle: &ConnectionHandle,
) -> Result<(), ShareError> {
    let mut signed_data = vec![0; RANDOM_SIGNATURE_LEN];
    let mut secret_id_hash = vec![0; SECRET_ID_HASH_LEN];
    rand::fill(signed_data.as_mut_slice());
    rand::fill(secret_id_hash.as_mut_slice());
    let encryption = frames::v1(FrameType::PairedKeyEncryption, |v1| {
        v1.paired_key_encryption = Some(PairedKeyEncryptionFrame {
            signed_data: Some(signed_data),
            secret_id_hash: Some(secret_id_hash),
            ..PairedKeyEncryptionFrame::default()
        });
    });
    frames::write(handle, &encryption).await?;
    frames::read_kind(
        connection,
        FrameType::PairedKeyEncryption,
        READ_TIMEOUT,
        "PairedKeyEncryption",
    )
    .await?;

    let result = frames::v1(FrameType::PairedKeyResult, |v1| {
        v1.paired_key_result = Some(PairedKeyResultFrame {
            status: Some(paired_key_result_frame::Status::Unable.into()),
            os_type: Some(local_os().into()),
        });
    });
    frames::write(handle, &result).await?;
    let peer = frames::read_kind(
        connection,
        FrameType::PairedKeyResult,
        READ_TIMEOUT,
        "PairedKeyResult",
    )
    .await?;
    tracing::debug!(result = ?peer.paired_key_result, "paired key result");
    Ok(())
}

/// The sharing enum has no Linux value; Linux reports unknown.
const fn local_os() -> OsType {
    if cfg!(target_os = "windows") {
        OsType::Windows
    } else if cfg!(target_os = "macos") {
        OsType::Macos
    } else {
        OsType::UnknownOsType
    }
}
