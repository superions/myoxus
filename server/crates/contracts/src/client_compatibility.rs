// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server ↔ Desktop version compatibility contract.
//!
//! This module is the single transport-neutral owner of the protocol-floor
//! constants projected through `/info`, GraphQL `serverConfig`, and Socket.IO
//! room admission (`myoxus-api`).
//!
//! It is intentionally separate from [`crate::client_update`] (`ClientUpdateControlV1`),
//! which governs Browser Web maintenance and cache-reset orchestration.

use serde::{Deserialize, Serialize};

/// Minimum Desktop client SemVer version compatible with this server.
///
/// This threshold represents the protocol-compatibility floor (starting with
/// the yrs 0.27 CRDT rollout boundary) and is deliberately independent of
/// `MYOXUS_SERVER_VERSION` so server upgrades that preserve wire compatibility
/// never trigger false warnings on supported Desktop clients.
pub const MIN_DESKTOP_VERSION: &str = "0.41.5";

/// Minimum Socket.IO sync client SemVer version accepted by the server.
///
/// Unifies the former `YRS_027_MIN_CLIENT_VERSION` constant so `/info`,
/// GraphQL `serverConfig`, and WebSocket admission share one source of truth.
pub const MIN_WEBSOCKET_PROTOCOL_VERSION: &str = "0.41.5";

/// Non-blocking Server ↔ Desktop version compatibility contract.
///
/// Projected through `GET /info` and GraphQL `serverConfig.clientCompatibility`
/// so Desktop clients can show a calm, non-destructive update notice when below
/// `minDesktopVersion` without disconnecting existing sessions or profiles.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientCompatibility {
  /// Minimum Desktop client SemVer version compatible with this server.
  pub min_desktop_version: String,
  /// Minimum Socket.IO sync client SemVer version accepted by this server.
  pub min_web_socket_protocol_version: String,
}

impl ClientCompatibility {
  /// Return the server's current protocol-compatibility floor.
  #[must_use]
  pub fn current() -> Self {
    Self {
      min_desktop_version: MIN_DESKTOP_VERSION.to_string(),
      min_web_socket_protocol_version: MIN_WEBSOCKET_PROTOCOL_VERSION.to_string(),
    }
  }
}

impl Default for ClientCompatibility {
  fn default() -> Self {
    Self::current()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn wire_contract_uses_declared_camel_case_shape() {
    let compatibility = ClientCompatibility::current();
    let json = serde_json::to_value(&compatibility).expect("serialize client compatibility");

    assert_eq!(json["minDesktopVersion"], MIN_DESKTOP_VERSION);
    assert_eq!(json["minWebSocketProtocolVersion"], MIN_WEBSOCKET_PROTOCOL_VERSION);
    assert!(json.get("min_desktop_version").is_none());
    assert!(json.get("min_web_socket_protocol_version").is_none());
    assert!(json.get("minWebsocketProtocolVersion").is_none());

    let roundtrip: ClientCompatibility = serde_json::from_value(json).expect("deserialize client compatibility");
    assert_eq!(roundtrip, compatibility);
  }

  #[test]
  fn unknown_fields_are_rejected() {
    let error = serde_json::from_value::<ClientCompatibility>(serde_json::json!({
      "minDesktopVersion": "0.41.5",
      "minWebSocketProtocolVersion": "0.41.5",
      "unexpected": true
    }))
    .expect_err("unknown fields must be rejected");

    assert!(error.to_string().contains("unknown field"));
  }

  #[test]
  fn floor_constants_are_independent_of_server_package_version() {
    let compatibility = ClientCompatibility::default();
    assert_eq!(compatibility.min_desktop_version, "0.41.5");
    assert_eq!(compatibility.min_web_socket_protocol_version, "0.41.5");
  }
}
