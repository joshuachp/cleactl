//! Astarte Device ID utilities (UUIDv4/v5 and base64url encoding).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eyre::{Context, eyre};
use uuid::Uuid;

/// Checks whether a string is a valid Astarte Device ID.
///
/// An Astarte Device ID is a 128-bit UUID encoded with URL-safe base64 without padding (22 chars),
/// where re-encoding the 16 decoded bytes yields the exact original string.
pub fn is_valid(device_id: &str) -> bool {
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(device_id) else {
        return false;
    };
    if bytes.len() != 16 {
        return false;
    }
    URL_SAFE_NO_PAD.encode(&bytes) == device_id
}

/// Generates a random Astarte Device ID backed by UUIDv4.
pub fn generate_random() -> String {
    let uuid = Uuid::new_v4();
    URL_SAFE_NO_PAD.encode(uuid.as_bytes())
}

/// Generates a deterministic Astarte Device ID from a namespace UUID and arbitrary bytes (UUIDv5).
pub fn generate_from_bytes(namespace: Uuid, unique_data: &[u8]) -> String {
    let uuid = Uuid::new_v5(&namespace, unique_data);
    URL_SAFE_NO_PAD.encode(uuid.as_bytes())
}

/// Generates a deterministic Astarte Device ID from a namespace UUID and string data (UUIDv5).
pub fn generate_from_str(namespace: Uuid, unique_data: &str) -> String {
    generate_from_bytes(namespace, unique_data.as_bytes())
}

/// Converts a valid Astarte Device ID into its underlying [`Uuid`].
pub fn to_uuid(device_id: &str) -> eyre::Result<Uuid> {
    if !is_valid(device_id) {
        return Err(eyre!("{device_id} is not a valid Astarte Device ID"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(device_id)
        .wrap_err("invalid base64url device ID")?;
    Uuid::from_slice(&bytes).wrap_err("invalid UUID length")
}

/// Encodes a [`Uuid`] into an Astarte Device ID string.
pub fn from_uuid(uuid: Uuid) -> String {
    URL_SAFE_NO_PAD.encode(uuid.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uuid_vectors() {
        let ns = Uuid::parse_str("f79ad91f-c638-4889-ae74-9d001a3b4cf8").unwrap();
        assert_eq!(
            generate_from_str(ns, "myidentifierdata"),
            "AJInS0w3VpWpuOqkXhgZdA"
        );

        let ns2 = Uuid::parse_str("b068931c-c450-342b-a3f5-b3d276ea4297").unwrap();
        assert_eq!(
            generate_from_str(ns2, "0099112233"),
            "dvt9mLDaWb2vW7bdBJwKCg"
        );
    }

    #[test]
    fn test_valid_and_roundtrip() {
        let id = generate_random();
        assert!(is_valid(&id));
        let u = to_uuid(&id).unwrap();
        assert_eq!(from_uuid(u), id);
    }

    #[test]
    fn test_invalid_device_ids() {
        assert!(!is_valid(""));
        assert!(!is_valid("not-a-device-id"));
        assert!(!is_valid("AJInS0w3VpWpuOqkXhgZdA=="));
        // Non-canonical trailing bits in last char (B instead of A)
        assert!(!is_valid("AJInS0w3VpWpuOqkXhgZdB"));
        assert!(to_uuid("invalid").is_err());
    }
}
