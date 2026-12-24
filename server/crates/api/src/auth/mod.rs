//! Authentication HTTP route handlers.
//!
//! This module groups the session-based authentication routes ([`base`]) and
//! OAuth2 flow routes ([`oauth`]). The public surface from `base` is
//! re-exported so callers can use `auth::*` without naming the sub-module.

pub mod base;
pub(crate) mod capabilities;
#[allow(dead_code)] // Mounted in MXP-05/MXP-06; preparatory MXP-01 protocol edge.
pub(crate) mod mcp_oauth;
pub mod oauth;
pub(crate) mod oidc;
pub mod saml;
pub(crate) mod sso;
pub mod webauthn;

pub use base::*;
