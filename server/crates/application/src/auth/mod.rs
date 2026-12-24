// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authentication application service and related types.
//!
//! This module implements the complete authentication domain for Myoxus:
//!
//! - **DTOs** — [`AuthUser`], [`AuthSession`], [`SessionSnapshot`], etc.
//! - **[`AuthStore`]** — the persistence port for all auth artefacts.
//! - **[`InMemoryAuthStore`]** — an in-memory implementation used by
//!   integration tests (also implements [`WorkspaceStore`]).
//! - **[`AuthService`]** — the high-level service that orchestrates sign-in,
//!   magic-link, OAuth, session management, avatar upload, and more.
//!
//! All crypto operations (password hashing, token generation) are self-
//! contained within this module. TLS / transport security is the
//! responsibility of the ingress layer and is out of scope here.

mod capabilities;
pub use capabilities::*;
mod in_memory;
pub use in_memory::*;
pub mod mfa;
pub use mfa::*;
mod password_policy;
pub use password_policy::*;
mod password_reset;
pub use password_reset::*;
mod preferences;
pub use preferences::*;
pub mod saml;
pub use saml::*;
mod saved_setup;
pub use saved_setup::*;
mod service;
pub use service::*;
mod store;
pub use store::*;
mod types;
pub use types::*;
pub mod webauthn;
pub use webauthn::*;

#[cfg(test)]
mod tests;
