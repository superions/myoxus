// SPDX-License-Identifier: AGPL-3.0-or-later
//! In-memory [`AuthStore`] and [`WorkspaceStore`] test double.

use std::collections::{HashMap, HashSet};
use std::sync::RwLock;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use myoxus_domain::entities::{
  DocRole, MembershipStatus, User, Workspace, WorkspaceInviteLink, WorkspaceMember, WorkspaceRole,
};
use myoxus_domain::ids::{InviteLinkId, UserId, WorkspaceId};

use crate::workspace::{UpdateWorkspace, WorkspaceClassification, WorkspaceStore};

use super::capabilities::AuthCapabilityAccountState;
use super::preferences::{EffectiveAssistance, UserPreferencesPatch, UserPreferencesRecord};
use super::store::AuthStore;
use super::types::{
  AccessToken, AuthError, AuthResult, AuthSession, AuthUser, AuthUserProjection, ConnectedAccount, EmailChangeCommit,
  HistoricalUserProfile, MagicLinkOtp, NewAccessToken, NewConnectedAccount, NewSession, PasswordResetCommit,
  PasswordUpdateCommit, SessionGroupLink, SessionRevocationBarrier, SessionRevocationCommit, SessionRevocationTarget,
  UpdateAuthUser, UserAdminRoleCommit, UserDeletionCommit, UserDeletionOptions, UserSuspensionCommit,
  VerificationToken, validate_email,
};

/// In-process auth + workspace store backed by `RwLock<HashMap<…>>`.
///
/// Used exclusively in integration tests.  This type implements both
/// [`AuthStore`] and [`WorkspaceStore`] so a single instance can be passed
/// wherever either trait is required.
#[derive(Debug, Default)]
pub struct InMemoryAuthStore {
  users_by_id: RwLock<HashMap<Uuid, AuthUser>>,
  users_by_email: RwLock<HashMap<String, Uuid>>,
  sessions: RwLock<HashMap<Uuid, AuthSession>>,
  session_group_links: RwLock<HashMap<Uuid, SessionGroupLink>>,
  pub(super) verification_tokens: RwLock<HashMap<String, VerificationToken>>,
  access_tokens: RwLock<HashMap<Uuid, AccessToken>>,
  user_preferences: RwLock<HashMap<Uuid, UserPreferencesRecord>>,
  connected_accounts: RwLock<HashMap<(String, String), ConnectedAccount>>,
  magic_link_otps: RwLock<HashMap<(String, String), MagicLinkOtp>>,
  workspaces: RwLock<HashMap<Uuid, Workspace>>,
  memberships: RwLock<HashMap<(Uuid, Uuid), WorkspaceMember>>,
  invite_links: RwLock<HashMap<Uuid, WorkspaceInviteLink>>,
  docs: RwLock<HashMap<Uuid, bool>>,
  doc_permissions: RwLock<HashMap<(Uuid, Uuid), DocRole>>,
  user_features: RwLock<HashMap<(Uuid, String), bool>>,
}

impl InMemoryAuthStore {
  fn fulfill_locked(
    users: &mut HashMap<Uuid, AuthUser>,
    emails: &mut HashMap<String, Uuid>,
    email: &str,
    name: Option<&str>,
    avatar_url: Option<&str>,
  ) -> AuthResult<AuthUser> {
    validate_email(email)?;
    let email = email.to_lowercase();
    if let Some(id) = emails.get(&email) {
      return users
        .get(id)
        .filter(Self::operational)
        .cloned()
        .ok_or(AuthError::NotFound("user".into()));
    }
    let user = AuthUser {
      id: Uuid::new_v4(),
      email: email.clone(),
      name: name.map(str::to_owned),
      avatar_url: avatar_url.map(str::to_owned),
      password_hash: None,
      is_admin: false,
      disabled: false,
      email_verified_at: None,
      registered: true,
    };
    emails.insert(email, user.id);
    users.insert(user.id, user.clone());
    Ok(user)
  }

  fn operational(user: &&AuthUser) -> bool {
    user.email != format!("deleted:{}", user.id)
  }

  /// Insert a user into both the by-id and by-email indexes.
  pub fn insert_user(&self, user: AuthUser) {
    let key = user.email.to_lowercase();

    let mut users_by_id = self.users_by_id.write().expect("in-memory users lock poisoned");
    users_by_id.insert(user.id, user.clone());

    let mut users_by_email = self.users_by_email.write().expect("in-memory email lock poisoned");
    users_by_email.insert(key, user.id);
  }

  /// Configure an explicit document-role override for permission tests.
  pub fn set_doc_role(&self, user_id: Uuid, doc_id: Uuid, role: DocRole) {
    self
      .doc_permissions
      .write()
      .expect("in-memory doc permissions lock poisoned")
      .insert((user_id, doc_id), role);
  }
}

fn map_auth_user_to_domain_user(u: &AuthUser) -> User {
  User {
    id: u.id,
    email: u.email.clone(),
    name: u.name.clone().unwrap_or_default(),
    password_hash: u.password_hash.clone(),
    avatar_url: u.avatar_url.clone(),
    avatar_key: u.avatar_url.clone(),
    status: if u.disabled {
      myoxus_domain::entities::AccountStatus::Disabled
    } else {
      myoxus_domain::entities::AccountStatus::Active
    },
    is_admin: u.is_admin,
    registered: u.registered,
    disabled: u.disabled,
    email_verified_at: u.email_verified_at,
    created_at: Utc::now(), // mock
    updated_at: Utc::now(), // mock
  }
}

#[async_trait]
impl AuthStore for InMemoryAuthStore {
  async fn insert_admin_user(&self, email: &str, name: Option<&str>) -> AuthResult<Option<AuthUser>> {
    let email = email.trim().to_lowercase();
    // Match insert_user/delete_user lock ordering and hold both indexes across
    // duplicate admission so two administrative callers cannot both win.
    let mut by_id = self.users_by_id.write().expect("in-memory users lock poisoned");
    let mut by_email = self.users_by_email.write().expect("in-memory email lock poisoned");
    if by_email.contains_key(&email) {
      return Ok(None);
    }
    let user = AuthUser {
      id: Uuid::new_v4(),
      email: email.clone(),
      name: name.map(str::to_owned),
      avatar_url: None,
      password_hash: None,
      is_admin: false,
      disabled: false,
      email_verified_at: None,
      registered: true,
    };
    by_email.insert(email, user.id);
    by_id.insert(user.id, user.clone());
    Ok(Some(user))
  }

  async fn auth_capability_account_state(&self) -> AuthResult<AuthCapabilityAccountState> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    Ok(AuthCapabilityAccountState {
      total_users: users.values().filter(Self::operational).count() as u64,
      active_password_users: users
        .values()
        .filter(|user| !user.disabled && user.registered && user.password_hash.is_some())
        .count() as u64,
    })
  }

  async fn get_user_by_email(&self, email: &str) -> AuthResult<Option<AuthUser>> {
    let key = email.to_lowercase();

    let maybe_user_id = {
      let users_by_email = self.users_by_email.read().expect("in-memory email lock poisoned");
      users_by_email.get(&key).copied()
    };

    let Some(user_id) = maybe_user_id else {
      return Ok(None);
    };

    let users_by_id = self.users_by_id.read().expect("in-memory users lock poisoned");
    Ok(users_by_id.get(&user_id).filter(Self::operational).cloned())
  }

  async fn get_user_by_id(&self, user_id: Uuid) -> AuthResult<Option<AuthUser>> {
    let users_by_id = self.users_by_id.read().expect("in-memory users lock poisoned");
    Ok(users_by_id.get(&user_id).filter(Self::operational).cloned())
  }

  async fn get_users_by_ids(&self, ids: &[Uuid]) -> AuthResult<HashMap<Uuid, AuthUser>> {
    let users_by_id = self.users_by_id.read().expect("in-memory users lock poisoned");
    let mut result = HashMap::with_capacity(ids.len());
    for id in ids {
      if let Some(user) = users_by_id.get(id).filter(Self::operational) {
        result.insert(*id, user.clone());
      }
    }
    Ok(result)
  }

  async fn get_historical_profiles(&self, ids: &[Uuid]) -> AuthResult<HashMap<Uuid, HistoricalUserProfile>> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    Ok(
      ids
        .iter()
        .filter_map(|id| users.get(id).map(|u| (*id, HistoricalUserProfile::from(u))))
        .collect(),
    )
  }

  async fn get_user_feature_override(&self, user_id: Uuid, feature_name: &str) -> AuthResult<Option<bool>> {
    Ok(
      self
        .user_features
        .read()
        .expect("in-memory user features lock poisoned")
        .get(&(user_id, feature_name.to_string()))
        .copied(),
    )
  }

  async fn get_user_feature_overrides(&self, user_ids: &[Uuid], feature_name: &str) -> AuthResult<HashMap<Uuid, bool>> {
    let features = self
      .user_features
      .read()
      .expect("in-memory user features lock poisoned");
    Ok(
      user_ids
        .iter()
        .filter_map(|user_id| {
          features
            .get(&(*user_id, feature_name.to_string()))
            .copied()
            .map(|activated| (*user_id, activated))
        })
        .collect(),
    )
  }

  async fn set_user_feature_override(
    &self,
    user_id: Uuid,
    feature_name: &str,
    activated: bool,
    _reason: &str,
  ) -> AuthResult<()> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if users.get(&user_id).filter(Self::operational).is_none() {
      return Err(AuthError::NotFound("user".into()));
    }
    if feature_name == "manager" {
      return Err(AuthError::InvalidInput("Manager is derived from OU memberships".into()));
    }
    self
      .user_features
      .write()
      .expect("in-memory user features lock poisoned")
      .insert((user_id, feature_name.to_string()), activated);
    Ok(())
  }

  async fn last_login_at(&self, user_id: Uuid) -> AuthResult<Option<DateTime<Utc>>> {
    Ok(
      self
        .sessions
        .read()
        .expect("in-memory sessions lock poisoned")
        .values()
        .filter(|session| session.user_id == user_id)
        .map(|session| session.created_at)
        .max(),
    )
  }

  async fn get_existing_emails(&self, emails: &[String]) -> AuthResult<HashSet<String>> {
    let users_by_email = self.users_by_email.read().expect("in-memory email lock poisoned");
    let mut result = HashSet::new();
    for email in emails {
      if users_by_email.contains_key(email) {
        result.insert(email.clone());
      }
    }
    Ok(result)
  }

  async fn fulfill_user(&self, email: &str, name: Option<&str>, avatar_url: Option<&str>) -> AuthResult<AuthUser> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let mut emails = self.users_by_email.write().expect("in-memory email lock poisoned");
    Self::fulfill_locked(&mut users, &mut emails, email, name, avatar_url)
  }

  async fn update_user(&self, user_id: Uuid, update: UpdateAuthUser) -> AuthResult<AuthUser> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get_mut(&user_id)
      .filter(|u| Self::operational(&&**u))
      .ok_or(AuthError::NotFound("user".into()))?;
    let mut emails = self.users_by_email.write().expect("in-memory email lock poisoned");
    // Reject a duplicate before changing any field, just like the SQL UPDATE.
    if let Some(email) = &update.email {
      let key = email.to_lowercase();
      if emails.get(&key).is_some_and(|existing| *existing != user_id) {
        return Err(AuthError::Storage("email already used".into()));
      }
    }
    if let Some(name) = update.name {
      user.name = name;
    }
    if let Some(avatar_url) = update.avatar_url {
      user.avatar_url = avatar_url;
    }
    if let Some(email) = update.email {
      emails.remove(&user.email.to_lowercase());
      emails.insert(email.to_lowercase(), user_id);
      user.email = email;
    }
    Ok(user.clone())
  }

  async fn commit_user_deletion_with_options(
    &self,
    user_id: Uuid,
    options: UserDeletionOptions,
  ) -> AuthResult<UserDeletionCommit> {
    let anonymized_name = options
      .anonymize_name
      .as_deref()
      .map(str::trim)
      .map(|name| {
        if name.is_empty() || name.len() > 120 {
          return Err(AuthError::InvalidInput(
            "anonymized name must be 1..=120 non-whitespace characters".into(),
          ));
        }
        Ok(name.to_string())
      })
      .transpose()?;
    // Match credential creation and the other account commits: user first,
    // then its indices/credentials, held until the in-memory commit completes.
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get(&user_id)
      .filter(Self::operational)
      .ok_or(AuthError::NotFound("user".into()))?;
    let projection = AuthUserProjection::from(user);
    let mut emails = self.users_by_email.write().expect("in-memory email lock poisoned");
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    let mut memberships = self.memberships.write().expect("in-memory memberships lock poisoned");
    let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");

    let mut shared_workspaces: Vec<Uuid> = workspaces
      .iter()
      .filter(|(id, workspace)| {
        workspace.owner_user_id == Some(user_id)
          && memberships.values().any(|member| {
            member.workspace_id == **id && member.user.id != user_id && member.status == MembershipStatus::Accepted
          })
      })
      .map(|(id, _)| *id)
      .collect();
    shared_workspaces.sort_unstable();
    if !shared_workspaces.is_empty() && !options.allow_shared_workspace_transfer_to_system {
      return Err(AuthError::InvalidInput(format!(
        "user owns {} shared workspace(s) requiring ownership transfer before erasure",
        shared_workspaces.len()
      )));
    }
    let mut revoked_session_ids = sessions
      .values()
      .filter(|s| s.user_id == user_id)
      .map(|s| s.id)
      .collect::<Vec<_>>();
    revoked_session_ids.sort_unstable();
    sessions.retain(|_, session| session.user_id != user_id);
    self
      .session_group_links
      .write()
      .expect("in-memory session group lock poisoned")
      .retain(|_, link| link.user_id != user_id && !revoked_session_ids.contains(&link.root_session_id));
    self
      .verification_tokens
      .write()
      .expect("in-memory token lock poisoned")
      .retain(|_, token| {
        token.user_id != Some(user_id)
          && token.email.as_deref().map(str::to_lowercase).as_deref() != Some(projection.email.to_lowercase().as_str())
      });
    self
      .magic_link_otps
      .write()
      .expect("in-memory otps lock poisoned")
      .retain(|(email, _), _| !email.eq_ignore_ascii_case(&projection.email));
    self
      .access_tokens
      .write()
      .expect("in-memory access-token lock poisoned")
      .retain(|_, token| token.user_id != user_id);
    self
      .connected_accounts
      .write()
      .expect("in-memory account lock poisoned")
      .retain(|_, account| account.user_id != user_id);
    self
      .user_preferences
      .write()
      .expect("in-memory preferences lock poisoned")
      .remove(&user_id);
    self
      .user_features
      .write()
      .expect("in-memory feature lock poisoned")
      .retain(|(id, _), _| *id != user_id);
    // Model the same ownership outcomes for the workspaces/root documents
    // represented by this test store. Memberships precede workspace locks.
    let mut deleted_workspaces = Vec::new();
    workspaces.retain(|id, workspace| {
      if workspace.owner_user_id != Some(user_id) {
        return true;
      }
      if memberships.values().any(|member| {
        member.workspace_id == *id && member.user.id != user_id && member.status == MembershipStatus::Accepted
      }) {
        workspace.owner_user_id = None;
        workspace.updated_at = Utc::now();
        true
      } else {
        deleted_workspaces.push(*id);
        false
      }
    });
    memberships
      .retain(|(workspace_id, member_id), _member| *member_id != user_id && !deleted_workspaces.contains(workspace_id));
    self
      .docs
      .write()
      .expect("in-memory docs lock poisoned")
      .retain(|id, _| !deleted_workspaces.contains(id));
    self
      .invite_links
      .write()
      .expect("in-memory links lock poisoned")
      .retain(|workspace_id, _| !deleted_workspaces.contains(workspace_id));
    self
      .doc_permissions
      .write()
      .expect("in-memory doc permissions lock poisoned")
      .retain(|(id, _), _| *id != user_id);
    emails.remove(&projection.email.to_lowercase());
    let user = users.get_mut(&user_id).expect("locked retained identity");
    if let Some(ref name) = anonymized_name {
      user.name = Some(name.clone());
    }
    user.email = format!("deleted:{user_id}");
    user.password_hash = None;
    user.avatar_url = None;
    user.email_verified_at = None;
    user.is_admin = false;
    user.disabled = true;
    let projection = AuthUserProjection {
      email: String::new(),
      name: anonymized_name.or(projection.name),
      avatar_url: None,
      is_admin: false,
      disabled: true,
      email_verified_at: None,
      has_password: false,
      ..projection
    };
    Ok(UserDeletionCommit {
      user: projection,
      revoked_session_ids,
      deleted_api_key_ids: Vec::new(),
      avatar_key: None,
      transferred_shared_workspace_ids: shared_workspaces,
    })
  }

  async fn commit_password_update(
    &self,
    user_id: Uuid,
    password_hash: String,
    changed_at: DateTime<Utc>,
  ) -> AuthResult<PasswordUpdateCommit> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get_mut(&user_id)
      .filter(|u| Self::operational(&&**u))
      .ok_or(AuthError::NotFound("user".to_string()))?;
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    let revoked_session_ids = sessions
      .values()
      .filter(|session| session.user_id == user_id)
      .map(|session| session.id)
      .collect::<Vec<_>>();

    user.password_hash = Some(password_hash);
    for session in sessions.values_mut().filter(|session| session.user_id == user_id) {
      session.revoked_at = Some(session.revoked_at.unwrap_or(changed_at));
    }

    Ok(PasswordUpdateCommit {
      user_id,
      revoked_session_ids,
    })
  }

  async fn commit_user_suspension(&self, user_id: Uuid, changed_at: DateTime<Utc>) -> AuthResult<UserSuspensionCommit> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get_mut(&user_id)
      .filter(|u| Self::operational(&&**u))
      .ok_or(AuthError::NotFound("user".to_string()))?;
    user.disabled = true;

    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    let revoked_session_ids = sessions
      .values_mut()
      .filter(|session| session.user_id == user_id)
      .map(|session| {
        session.revoked_at = Some(session.revoked_at.unwrap_or(changed_at));
        session.id
      })
      .collect();

    Ok(UserSuspensionCommit {
      user: AuthUserProjection::from(&*user),
      revoked_session_ids,
      deleted_api_key_ids: Vec::new(),
    })
  }

  async fn commit_user_admin_role(&self, user_id: Uuid, is_admin: bool) -> AuthResult<UserAdminRoleCommit> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get_mut(&user_id)
      .filter(|u| Self::operational(&&**u))
      .ok_or(AuthError::NotFound("user".into()))?;
    let sessions = self.sessions.read().expect("in-memory sessions lock poisoned");
    let mut session_ids = sessions
      .values()
      .filter(|session| session.user_id == user_id)
      .map(|session| session.id)
      .collect::<Vec<_>>();
    session_ids.sort_unstable();
    let previous_is_admin = user.is_admin;
    user.is_admin = is_admin;
    Ok(UserAdminRoleCommit {
      user_id,
      previous_is_admin,
      is_admin,
      session_ids,
    })
  }

  async fn set_user_disabled(&self, user_id: Uuid, disabled: bool) -> AuthResult<AuthUser> {
    let mut users_by_id = self.users_by_id.write().expect("in-memory users lock poisoned");
    if let Some(user) = users_by_id.get_mut(&user_id).filter(|u| Self::operational(&&**u)) {
      user.disabled = disabled;
      Ok(user.clone())
    } else {
      Err(AuthError::NotFound("user".into()))
    }
  }

  async fn set_email_verified(&self, user_id: Uuid, verified_at: DateTime<Utc>) -> AuthResult<()> {
    let mut users_by_id = self.users_by_id.write().expect("in-memory users lock poisoned");
    if let Some(user) = users_by_id.get_mut(&user_id).filter(|u| Self::operational(&&**u)) {
      user.email_verified_at = Some(verified_at);
      Ok(())
    } else {
      Err(AuthError::NotFound("user".into()))
    }
  }

  async fn create_session(&self, session: NewSession) -> AuthResult<AuthSession> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    let Some(user) = users.get(&session.user_id) else {
      return Err(AuthError::AuthenticationRequired);
    };
    if user.disabled {
      return Err(AuthError::AuthenticationRequired);
    }

    let created = AuthSession {
      id: session.id,
      user_id: session.user_id,
      csrf_token: session.csrf_token,
      user_agent: session.user_agent,
      ip_address: session.ip_address,
      expires_at: session.expires_at,
      refresh_after: session.refresh_after,
      revoked_at: None,
      created_at: session.created_at,
    };

    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    sessions.insert(created.id, created.clone());
    Ok(created)
  }

  async fn get_session(&self, session_id: Uuid) -> AuthResult<Option<AuthSession>> {
    let sessions = self.sessions.read().expect("in-memory sessions lock poisoned");
    Ok(sessions.get(&session_id).cloned())
  }

  async fn list_active_user_sessions(&self, user_id: Uuid, now: DateTime<Utc>) -> AuthResult<Vec<AuthSession>> {
    let sessions = self.sessions.read().expect("in-memory sessions lock poisoned");
    let mut active: Vec<AuthSession> = sessions
      .values()
      .filter(|s| s.user_id == user_id && s.revoked_at.is_none() && s.expires_at > now)
      .cloned()
      .collect();
    active.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    Ok(active)
  }

  async fn refresh_session(
    &self,
    session_id: Uuid,
    expires_at: DateTime<Utc>,
    refresh_after: DateTime<Utc>,
  ) -> AuthResult<()> {
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    if let Some(session) = sessions.get_mut(&session_id) {
      session.expires_at = expires_at;
      session.refresh_after = refresh_after;
    }
    Ok(())
  }

  async fn commit_session_revocation(
    &self,
    target: &SessionRevocationTarget,
    revoked_at: DateTime<Utc>,
    barrier: &dyn SessionRevocationBarrier,
  ) -> AuthResult<SessionRevocationCommit> {
    let user_id = if let SessionRevocationTarget::User(filter) = target {
      let users = self.users_by_id.read().expect("in-memory users lock poisoned");
      users
        .values()
        .find(|u| u.email == *filter || u.id.to_string() == *filter)
        .map(|u| u.id)
    } else {
      None
    };
    let captured: Vec<(Uuid, Uuid)> = {
      let sessions = self.sessions.read().expect("in-memory sessions lock poisoned");
      sessions
        .values()
        .filter(|s| match target {
          SessionRevocationTarget::Session(id) => s.id == *id,
          SessionRevocationTarget::User(_) => Some(s.user_id) == user_id,
          SessionRevocationTarget::UserOtherSessions {
            user_id,
            keep_session_id,
          } => s.user_id == *user_id && s.id != *keep_session_id,
          SessionRevocationTarget::All => true,
        })
        .map(|s| (s.id, s.user_id))
        .collect()
    };
    let users: Vec<Uuid> = captured
      .iter()
      .map(|(_, user)| *user)
      .collect::<std::collections::BTreeSet<_>>()
      .into_iter()
      .collect();
    let epochs = barrier.block(&users).await?;
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    let mut commit = SessionRevocationCommit {
      sessions: captured.clone(),
      revoked_count: 0,
      epochs,
    };
    for (id, _) in captured {
      if let Some(session) = sessions.get_mut(&id).filter(|s| s.revoked_at.is_none()) {
        session.revoked_at = Some(revoked_at);
        commit.revoked_count += 1;
      }
    }
    Ok(commit)
  }

  async fn revoke_session(&self, session_id: Uuid, revoked_at: DateTime<Utc>) -> AuthResult<()> {
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    if let Some(session) = sessions.get_mut(&session_id) {
      session.revoked_at = Some(revoked_at);
    }
    Ok(())
  }

  async fn revoke_all_user_sessions(&self, user_id: Uuid, revoked_at: DateTime<Utc>) -> AuthResult<()> {
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    for session in sessions.values_mut() {
      if session.user_id == user_id {
        session.revoked_at = Some(revoked_at);
      }
    }
    Ok(())
  }

  async fn get_session_group_root(&self, session_id: Uuid) -> AuthResult<Option<Uuid>> {
    Ok(
      self
        .session_group_links
        .read()
        .expect("in-memory session-group lock poisoned")
        .get(&session_id)
        .map(|link| link.root_session_id),
    )
  }

  async fn upsert_session_group_link(&self, link: SessionGroupLink) -> AuthResult<()> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if users.get(&link.user_id).filter(Self::operational).is_none() {
      return Err(AuthError::NotFound("user".into()));
    }
    let mut links = self
      .session_group_links
      .write()
      .expect("in-memory session-group lock poisoned");
    if links.len() >= 50_000 {
      let mut oldest = links
        .values()
        .map(|item| (item.session_id, item.created_at))
        .collect::<Vec<_>>();
      oldest.sort_by_key(|(_, created_at)| *created_at);
      let evict_count = oldest.len() / 2;
      for (session_id, _) in oldest.into_iter().take(evict_count) {
        links.remove(&session_id);
      }
    }
    links.insert(link.session_id, link);
    Ok(())
  }

  async fn delete_session_group_link(&self, session_id: Uuid) -> AuthResult<()> {
    self
      .session_group_links
      .write()
      .expect("in-memory session-group lock poisoned")
      .remove(&session_id);
    Ok(())
  }

  async fn list_session_group_sessions(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>> {
    let links = self
      .session_group_links
      .read()
      .expect("in-memory session-group lock poisoned");
    let mut links = links
      .values()
      .filter(|link| link.root_session_id == root_session_id)
      .copied()
      .collect::<Vec<_>>();
    links.sort_by_key(|link| link.created_at);
    Ok(links.into_iter().map(|link| link.session_id).collect())
  }

  async fn list_session_group_users(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>> {
    let links = self
      .session_group_links
      .read()
      .expect("in-memory session-group lock poisoned");
    let mut first_link = HashMap::<Uuid, DateTime<Utc>>::new();
    for link in links.values().filter(|link| link.root_session_id == root_session_id) {
      first_link
        .entry(link.user_id)
        .and_modify(|created_at| *created_at = (*created_at).min(link.created_at))
        .or_insert(link.created_at);
    }
    let mut users = first_link.into_iter().collect::<Vec<_>>();
    users.sort_by_key(|(_, created_at)| *created_at);
    Ok(users.into_iter().map(|(user_id, _)| user_id).collect())
  }

  async fn find_session_group_session_for_user(
    &self,
    root_session_id: Uuid,
    user_id: Uuid,
  ) -> AuthResult<Option<Uuid>> {
    let links = self
      .session_group_links
      .read()
      .expect("in-memory session-group lock poisoned");
    Ok(
      links
        .values()
        .filter(|link| link.root_session_id == root_session_id && link.user_id == user_id)
        .max_by_key(|link| link.created_at)
        .map(|link| link.session_id),
    )
  }

  async fn create_verification_token(
    &self,
    user_id: Option<Uuid>,
    kind: &str,
    token_hash: &str,
    email: Option<&str>,
    expires_at: DateTime<Utc>,
    extra: Option<serde_json::Value>,
  ) -> AuthResult<VerificationToken> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if user_id.is_some_and(|id| users.get(&id).filter(Self::operational).is_none()) {
      return Err(AuthError::NotFound("user".into()));
    }
    let token = VerificationToken {
      id: Uuid::new_v4(),
      user_id,
      kind: kind.to_string(),
      token_hash: token_hash.to_string(),
      email: email.map(|e| e.to_string()),
      expires_at,
      used_at: None,
      created_at: Utc::now(),
      extra,
    };

    let mut tokens = self
      .verification_tokens
      .write()
      .expect("in-memory tokens lock poisoned");
    tokens.insert(token_hash.to_string(), token.clone());
    Ok(token)
  }

  async fn get_verification_token(&self, token_hash: &str) -> AuthResult<Option<VerificationToken>> {
    let tokens = self.verification_tokens.read().expect("in-memory tokens lock poisoned");
    Ok(tokens.get(token_hash).cloned())
  }

  async fn find_verification_token(
    &self,
    kind: &str,
    token_hash: &str,
    user_id: Option<Uuid>,
  ) -> AuthResult<Option<VerificationToken>> {
    let tokens = self.verification_tokens.read().expect("in-memory tokens lock poisoned");
    Ok(
      tokens
        .get(token_hash)
        .filter(|t| t.kind == kind && (user_id.is_none() || t.user_id == user_id))
        .cloned(),
    )
  }

  async fn consume_verification_token(&self, token_hash: &str, used_at: DateTime<Utc>) -> AuthResult<()> {
    let mut tokens = self
      .verification_tokens
      .write()
      .expect("in-memory tokens lock poisoned");
    if let Some(token) = tokens.get_mut(token_hash) {
      token.used_at = Some(used_at);
    }
    Ok(())
  }

  async fn commit_email_change(
    &self,
    user_id: Uuid,
    token_hash: &str,
    email: &str,
    changed_at: DateTime<Utc>,
    barrier: &dyn SessionRevocationBarrier,
  ) -> AuthResult<EmailChangeCommit> {
    let token = self
      .find_verification_token("VerifyEmail", token_hash, Some(user_id))
      .await?
      .filter(|t| t.used_at.is_none())
      .ok_or(AuthError::InvalidToken)?;
    if token.expires_at <= Utc::now().max(changed_at) {
      return Err(AuthError::ExpiredToken);
    }
    let epochs = barrier.block(&[user_id]).await?;
    // Never hold synchronous store locks across Redis awaits. Revalidate all
    // durable inputs together after fencing, in the account-first lock order.
    let result = (|| {
      let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
      let user = users
        .get_mut(&user_id)
        .filter(|u| Self::operational(&&**u) && !u.disabled)
        .ok_or(AuthError::InvalidToken)?;
      let mut emails = self.users_by_email.write().expect("in-memory email lock poisoned");
      let mut tokens = self
        .verification_tokens
        .write()
        .expect("in-memory tokens lock poisoned");
      let token = tokens
        .get_mut(token_hash)
        .filter(|t| t.kind == "VerifyEmail" && t.user_id == Some(user_id) && t.used_at.is_none())
        .ok_or(AuthError::InvalidToken)?;
      if token.expires_at <= Utc::now().max(changed_at) {
        return Err(AuthError::ExpiredToken);
      }
      let key = email.to_lowercase();
      if emails.get(&key).is_some_and(|id| *id != user_id) {
        return Err(AuthError::ActionForbidden);
      }
      let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
      let revoked_session_ids = sessions
        .values()
        .filter(|s| s.user_id == user_id)
        .map(|s| s.id)
        .collect();
      emails.remove(&user.email.to_lowercase());
      emails.insert(key, user_id);
      user.email = email.to_string();
      user.email_verified_at = Some(changed_at);
      token.used_at = Some(changed_at);
      for session in sessions.values_mut().filter(|s| s.user_id == user_id) {
        session.revoked_at = Some(session.revoked_at.unwrap_or(changed_at));
      }
      Ok((user.clone(), revoked_session_ids))
    })();
    match result {
      Ok((user, revoked_session_ids)) => Ok(EmailChangeCommit {
        user,
        revoked_session_ids,
        epochs,
      }),
      Err(error) => {
        barrier.rollback(&epochs).await;
        Err(error)
      }
    }
  }

  async fn commit_password_reset(
    &self,
    token_hash: &str,
    password_hash: String,
    changed_at: DateTime<Utc>,
  ) -> AuthResult<PasswordResetCommit> {
    // Resolve the identity without holding the token lock, then follow the
    // user-first commit order used by deletion. Revalidate the token under
    // both locks before any write; otherwise reset/deletion could deadlock.
    let user_id = self
      .verification_tokens
      .read()
      .expect("in-memory tokens lock poisoned")
      .get(token_hash)
      .filter(|token| token.kind == "ChangePassword")
      .and_then(|token| token.user_id)
      .ok_or(AuthError::InvalidToken)?;
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let user = users
      .get_mut(&user_id)
      .filter(|u| Self::operational(&&**u))
      .ok_or(AuthError::InvalidToken)?;
    let mut tokens = self
      .verification_tokens
      .write()
      .expect("in-memory tokens lock poisoned");
    let token = tokens
      .get_mut(token_hash)
      .filter(|token| token.kind == "ChangePassword" && token.user_id == Some(user_id))
      .ok_or(AuthError::InvalidToken)?;
    if token.used_at.is_some() {
      return Err(AuthError::InvalidToken);
    }
    if token.expires_at <= changed_at {
      return Err(AuthError::ExpiredToken);
    }
    let mut sessions = self.sessions.write().expect("in-memory sessions lock poisoned");
    let revoked_session_ids = sessions
      .values()
      .filter(|session| session.user_id == user_id)
      .map(|session| session.id)
      .collect::<Vec<_>>();

    user.password_hash = Some(password_hash);
    token.used_at = Some(changed_at);
    for session in sessions.values_mut().filter(|session| session.user_id == user_id) {
      session.revoked_at = Some(session.revoked_at.unwrap_or(changed_at));
    }

    Ok(PasswordResetCommit {
      user_id,
      revoked_session_ids,
    })
  }

  async fn create_access_token(&self, input: NewAccessToken) -> AuthResult<AccessToken> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if users.get(&input.user_id).filter(Self::operational).is_none() {
      return Err(AuthError::NotFound("user".into()));
    }
    let token = AccessToken {
      id: Uuid::new_v4(),
      user_id: input.user_id,
      name: input.name,
      token_hash: input.token_hash,
      expires_at: input.expires_at,
      created_at: Utc::now(),
      last_used_at: None,
    };
    let mut tokens = self
      .access_tokens
      .write()
      .expect("in-memory access tokens lock poisoned");
    tokens.insert(token.id, token.clone());
    Ok(token)
  }

  async fn list_access_tokens(&self, user_id: Uuid) -> AuthResult<Vec<AccessToken>> {
    let tokens = self
      .access_tokens
      .read()
      .expect("in-memory access tokens lock poisoned");
    Ok(tokens.values().filter(|t| t.user_id == user_id).cloned().collect())
  }

  async fn revoke_access_token(&self, id: Uuid, user_id: Uuid) -> AuthResult<()> {
    let mut tokens = self
      .access_tokens
      .write()
      .expect("in-memory access tokens lock poisoned");
    if let Some(token) = tokens.get(&id)
      && token.user_id == user_id
    {
      tokens.remove(&id);
    }
    Ok(())
  }

  async fn get_user_preferences(&self, user_id: Uuid) -> AuthResult<UserPreferencesRecord> {
    let preferences = self
      .user_preferences
      .read()
      .expect("in-memory user preferences lock poisoned");
    Ok(preferences.get(&user_id).cloned().unwrap_or_default())
  }

  async fn acknowledge_workspace_starter_assistance(&self, _actor: Uuid, _request_id: Uuid) -> AuthResult<()> {
    Err(AuthError::Storage(
      "in-memory Workspace starter receipts unavailable".into(),
    ))
  }

  async fn get_assistance(
    &self,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    project_id: Option<Uuid>,
  ) -> AuthResult<EffectiveAssistance> {
    if project_id.is_some() {
      return Err(AuthError::NotFound("project".into()));
    }
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    if let Some(id) = workspace_id
      && (workspaces
        .get(&id)
        .is_none_or(|workspace| workspace.deleted_at.is_some())
        || memberships
          .get(&(id, user_id))
          .is_none_or(|member| member.status != MembershipStatus::Accepted))
    {
      return Err(AuthError::ActionForbidden);
    }
    let preferences = self
      .user_preferences
      .read()
      .expect("in-memory user preferences lock poisoned");
    Ok(
      preferences
        .get(&user_id)
        .cloned()
        .unwrap_or_default()
        .values
        .resolve_assistance(workspace_id, None),
    )
  }

  async fn patch_user_preferences(
    &self,
    user_id: Uuid,
    patch: UserPreferencesPatch,
  ) -> AuthResult<UserPreferencesRecord> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if users.get(&user_id).filter(Self::operational).is_none() {
      return Err(AuthError::NotFound("user".into()));
    }
    patch.validate_assistance_scopes()?;
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    for workspace_id in patch
      .workspace_assistance_overrides
      .iter()
      .map(|value| value.workspace_id)
      .chain(
        patch
          .project_assistance_overrides
          .iter()
          .map(|value| value.workspace_id),
      )
    {
      if workspaces
        .get(&workspace_id)
        .is_none_or(|workspace| workspace.deleted_at.is_some())
        || memberships
          .get(&(workspace_id, user_id))
          .is_none_or(|member| member.status != MembershipStatus::Accepted)
      {
        return Err(AuthError::ActionForbidden);
      }
    }
    // This store has no Database aggregates; Project targets cannot be admitted.
    if !patch.project_assistance_overrides.is_empty() {
      return Err(AuthError::NotFound("project".into()));
    }
    let mut preferences = self
      .user_preferences
      .write()
      .expect("in-memory user preferences lock poisoned");
    let mut values = preferences.get(&user_id).cloned().unwrap_or_default().values;
    values.apply_patch(patch)?;
    let record = UserPreferencesRecord {
      values,
      updated_at: Some(Utc::now()),
    };
    preferences.insert(user_id, record.clone());
    Ok(record)
  }

  async fn has_shared_workspace(&self, user_id1: Uuid, user_id2: Uuid) -> AuthResult<bool> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    let mut user1_workspaces = HashSet::new();
    for ((workspace_id, user_id), member) in memberships.iter() {
      if *user_id == user_id1 && member.status == MembershipStatus::Accepted {
        user1_workspaces.insert(*workspace_id);
      }
    }
    for ((workspace_id, user_id), member) in memberships.iter() {
      if *user_id == user_id2 && member.status == MembershipStatus::Accepted && user1_workspaces.contains(workspace_id)
      {
        return Ok(true);
      }
    }
    Ok(false)
  }

  async fn get_workspace_role(&self, user_id: Uuid, workspace_id: Uuid) -> AuthResult<Option<WorkspaceRole>> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    Ok(
      memberships
        .get(&(workspace_id, user_id))
        .filter(|m| m.status == MembershipStatus::Accepted)
        .map(|m| m.role),
    )
  }

  async fn get_doc_role(&self, user_id: Uuid, doc_id: Uuid) -> AuthResult<Option<DocRole>> {
    Ok(
      self
        .doc_permissions
        .read()
        .expect("in-memory doc permissions lock poisoned")
        .get(&(user_id, doc_id))
        .copied(),
    )
  }

  async fn get_doc_roles_bulk(&self, user_id: Uuid, doc_ids: &[Uuid]) -> AuthResult<HashMap<Uuid, DocRole>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let permissions = self
      .doc_permissions
      .read()
      .expect("in-memory doc permissions lock poisoned");
    Ok(
      doc_ids
        .iter()
        .filter_map(|doc_id| {
          permissions
            .get(&(user_id, *doc_id))
            .copied()
            .map(|role| (*doc_id, role))
        })
        .collect(),
    )
  }

  async fn get_connected_account(
    &self,
    provider: &str,
    provider_account_id: &str,
  ) -> AuthResult<Option<ConnectedAccount>> {
    let accounts = self
      .connected_accounts
      .read()
      .expect("in-memory connected accounts lock poisoned");
    Ok(
      accounts
        .get(&(provider.to_string(), provider_account_id.to_string()))
        .cloned(),
    )
  }

  async fn create_connected_account(&self, input: NewConnectedAccount) -> AuthResult<ConnectedAccount> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    if users.get(&input.user_id).filter(Self::operational).is_none() {
      return Err(AuthError::NotFound("user".into()));
    }
    let account = ConnectedAccount {
      id: Uuid::new_v4(),
      user_id: input.user_id,
      provider: input.provider.clone(),
      provider_account_id: input.provider_account_id.clone(),
      access_token: input.access_token,
      refresh_token: input.refresh_token,
      expires_at: input.expires_at,
      created_at: Utc::now(),
    };
    let mut accounts = self
      .connected_accounts
      .write()
      .expect("in-memory connected accounts lock poisoned");
    accounts.insert((input.provider, input.provider_account_id), account.clone());
    Ok(account)
  }

  async fn update_connected_account(
    &self,
    id: Uuid,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_at: Option<DateTime<Utc>>,
  ) -> AuthResult<()> {
    let mut accounts = self
      .connected_accounts
      .write()
      .expect("in-memory connected accounts lock poisoned");
    for account in accounts.values_mut() {
      if account.id == id {
        account.access_token = access_token;
        account.refresh_token = refresh_token;
        account.expires_at = expires_at;
        break;
      }
    }
    Ok(())
  }

  async fn upsert_magic_link_otp(&self, otp: MagicLinkOtp) -> AuthResult<()> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    let tokens = self.verification_tokens.read().expect("in-memory tokens lock poisoned");
    let token = tokens
      .values()
      .find(|token| token.id == otp.verification_token_id && token.kind == "SignIn" && token.used_at.is_none())
      .ok_or(AuthError::InvalidToken)?;
    if token
      .user_id
      .is_some_and(|id| users.get(&id).filter(Self::operational).is_none())
    {
      return Err(AuthError::InvalidToken);
    }
    let mut otps = self.magic_link_otps.write().expect("in-memory otps lock poisoned");
    otps.retain(|(email, _), _| !email.eq_ignore_ascii_case(&otp.email));
    otps.insert((otp.email.clone(), otp.otp.clone()), otp);
    Ok(())
  }

  async fn get_magic_link_otp(&self, email: &str, otp: &str) -> AuthResult<Option<MagicLinkOtp>> {
    let otps = self.magic_link_otps.read().expect("in-memory otps lock poisoned");
    Ok(otps.get(&(email.to_string(), otp.to_string())).cloned())
  }

  async fn consume_magic_link_otp(
    &self,
    email: &str,
    otp: &str,
    client_nonce: Option<&str>,
    used_at: DateTime<Utc>,
  ) -> AuthResult<AuthUser> {
    let mut users = self.users_by_id.write().expect("in-memory users lock poisoned");
    let mut emails = self.users_by_email.write().expect("in-memory email lock poisoned");
    let mut tokens = self
      .verification_tokens
      .write()
      .expect("in-memory tokens lock poisoned");
    let mut otps = self.magic_link_otps.write().expect("in-memory otps lock poisoned");
    let key = (email.to_string(), otp.to_string());
    let code = otps.get(&key).ok_or(AuthError::InvalidToken)?;
    let token = tokens
      .values_mut()
      .find(|v| {
        v.id == code.verification_token_id
          && v.kind == "SignIn"
          && v.used_at.is_none()
          && v.email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(email))
      })
      .ok_or(AuthError::InvalidToken)?;
    if code.expires_at <= used_at || token.expires_at <= used_at {
      return Err(AuthError::ExpiredToken);
    }
    if code.client_nonce.as_deref() != client_nonce {
      return Err(AuthError::ActionForbidden);
    }
    let user = if let Some(id) = token.user_id {
      users
        .get(&id)
        .filter(Self::operational)
        .cloned()
        .ok_or(AuthError::InvalidToken)?
    } else {
      Self::fulfill_locked(&mut users, &mut emails, email, None, None)?
    };
    token.used_at = Some(used_at);
    otps.remove(&key);
    Ok(user)
  }
}

#[async_trait]
impl WorkspaceStore for InMemoryAuthStore {
  async fn has_accepted_member(&self, workspace_id: WorkspaceId, user_id: UserId) -> AuthResult<bool> {
    if self
      .get_workspace(workspace_id)
      .await?
      .is_none_or(|workspace| workspace.deleted_at.is_some())
    {
      return Ok(false);
    }
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    Ok(
      memberships
        .get(&(workspace_id, user_id))
        .is_some_and(|member| member.status == MembershipStatus::Accepted),
    )
  }
  async fn accepted_member_by_email(&self, workspace_id: WorkspaceId, email: &str) -> AuthResult<Option<UserId>> {
    Ok(
      self
        .accepted_members_for_lookup(workspace_id)
        .await?
        .into_iter()
        .find(|member| {
          member
            .handle
            .as_deref()
            .is_some_and(|handle| handle.trim().eq_ignore_ascii_case(email.trim()))
        })
        .map(|member| member.user_id),
    )
  }
  async fn accepted_members_for_lookup(
    &self,
    workspace_id: WorkspaceId,
  ) -> AuthResult<Vec<myoxus_domain::entities::WorkspaceMemberLookupRow>> {
    if self
      .get_workspace(workspace_id)
      .await?
      .is_none_or(|workspace| workspace.deleted_at.is_some())
    {
      return Ok(Vec::new());
    }
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    let mut members = memberships
      .values()
      .filter(|member| member.workspace_id == workspace_id && member.status == MembershipStatus::Accepted)
      .map(|member| myoxus_domain::entities::WorkspaceMemberLookupRow {
        user_id: member.user.id,
        display_name: member.user.name.clone(),
        handle: Some(member.user.email.clone()),
      })
      .collect::<Vec<_>>();
    members.sort_by_key(|member| member.display_name.to_lowercase());
    Ok(members)
  }

  async fn workspace_classification(&self, workspace_id: Uuid) -> AuthResult<Option<WorkspaceClassification>> {
    Ok(
      self
        .workspaces
        .read()
        .expect("in-memory workspaces lock poisoned")
        .get(&workspace_id)
        .map(|workspace| {
          if workspace.owner_user_id.is_some() {
            WorkspaceClassification::UserOwned
          } else {
            WorkspaceClassification::Shared
          }
        }),
    )
  }
  async fn create_workspace(&self, owner_id: UserId, name: crate::workspace::WorkspaceName) -> AuthResult<Workspace> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    let user = users
      .get(&owner_id)
      .filter(Self::operational)
      .ok_or(AuthError::NotFound("user".into()))?;
    let mut memberships = self.memberships.write().expect("in-memory memberships lock poisoned");
    let ws = Workspace {
      initial_content_policy: Default::default(),
      id: Uuid::new_v4(),
      owner_user_id: Some(owner_id),
      name: name.display().to_string(),
      description: String::new(),
      overview_settings: Default::default(),
      overview_revision: 0,
      avatar_key: None,
      public: false,
      enable_ai: false,
      enable_sharing: true,
      enable_url_preview: false,
      enable_doc_embedding: false,
      created_at: Utc::now(),
      updated_at: Utc::now(),
      deleted_at: None,
    };
    {
      let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");
      workspaces.insert(ws.id, ws.clone());
    }

    memberships.insert(
      (ws.id, owner_id),
      WorkspaceMember {
        workspace_id: ws.id,
        user: map_auth_user_to_domain_user(user),
        role: WorkspaceRole::Owner,
        status: MembershipStatus::Accepted,
        invited_by_user_id: None,
        direct_role: Some(WorkspaceRole::Owner),
        ou_role: None,
        ou_names: Vec::new(),
        invite_id: Some(Uuid::new_v4()),
      },
    );

    Ok(ws)
  }

  async fn get_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<Option<Workspace>> {
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    Ok(workspaces.get(&workspace_id).cloned())
  }

  async fn list_user_workspaces(&self, user_id: UserId) -> AuthResult<Vec<Workspace>> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");

    let ws_ids: Vec<WorkspaceId> = memberships
      .iter()
      .filter(|((_, uid), m)| *uid == user_id && m.status == MembershipStatus::Accepted)
      .map(|((ws_id, _), _)| *ws_id)
      .collect();

    Ok(
      ws_ids
        .into_iter()
        .filter_map(|id| workspaces.get(&id).cloned())
        .collect(),
    )
  }

  async fn update_workspace(&self, workspace_id: WorkspaceId, update: UpdateWorkspace) -> AuthResult<Workspace> {
    let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");
    if let Some(ws) = workspaces.get_mut(&workspace_id) {
      if let Some(patch) = &update.overview {
        let (settings, revision) = patch.apply(workspace_id, &ws.overview_settings, ws.overview_revision)?;
        ws.overview_settings = settings;
        ws.overview_revision = revision;
      }
      if let Some(name) = update.name {
        ws.name = name.display().to_string();
      }
      if let Some(public) = update.public {
        ws.public = public;
      }
      if let Some(enable_ai) = update.enable_ai {
        ws.enable_ai = enable_ai;
      }
      if let Some(enable_sharing) = update.enable_sharing {
        ws.enable_sharing = enable_sharing;
      }
      if let Some(enable_url_preview) = update.enable_url_preview {
        ws.enable_url_preview = enable_url_preview;
      }
      if let Some(enable_doc_embedding) = update.enable_doc_embedding {
        ws.enable_doc_embedding = enable_doc_embedding;
      }
      ws.updated_at = Utc::now();
      Ok(ws.clone())
    } else {
      Err(AuthError::Storage("Workspace not found".into()))
    }
  }

  async fn delete_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<()> {
    let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");
    workspaces.remove(&workspace_id);
    Ok(())
  }

  async fn list_workspace_members(
    &self,
    workspace_id: WorkspaceId,
    skip: i64,
    take: i64,
    query: Option<String>,
  ) -> AuthResult<Vec<WorkspaceMember>> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");

    let query = query.map(|q| q.to_lowercase());

    let members: Vec<WorkspaceMember> = memberships
      .values()
      .filter(|m| m.workspace_id == workspace_id)
      .filter(|m| {
        if let Some(q) = &query {
          m.user.email.to_lowercase().contains(q) || m.user.name.to_lowercase().contains(q)
        } else {
          true
        }
      })
      .skip(skip as usize)
      .take(take as usize)
      .cloned()
      .collect();

    Ok(members)
  }

  async fn count_workspace_members(&self, workspace_id: WorkspaceId) -> AuthResult<i64> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    Ok(memberships.values().filter(|m| m.workspace_id == workspace_id).count() as i64)
  }

  async fn get_workspace_owner(&self, workspace_id: WorkspaceId) -> AuthResult<Option<User>> {
    let users_by_id = self.users_by_id.read().expect("in-memory users lock poisoned");
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");

    if let Some(ws) = workspaces.get(&workspace_id)
      && let Some(owner_id) = ws.owner_user_id
      && let Some(user) = users_by_id.get(&owner_id)
    {
      return Ok(Some(map_auth_user_to_domain_user(user)));
    }
    Ok(None)
  }

  async fn add_or_update_member(
    &self,
    workspace_id: WorkspaceId,
    user_id: UserId,
    role: WorkspaceRole,
    status: MembershipStatus,
    inviter_id: Option<UserId>,
  ) -> AuthResult<WorkspaceMember> {
    let users = self.users_by_id.read().expect("in-memory users lock poisoned");
    let mut memberships = self.memberships.write().expect("in-memory memberships lock poisoned");
    let user = users
      .get(&user_id)
      .filter(Self::operational)
      .ok_or_else(|| AuthError::NotFound("user".into()))?;

    let prior = memberships.get(&(workspace_id, user_id));
    let member = WorkspaceMember {
      workspace_id,
      invited_by_user_id: inviter_id.or_else(|| prior.and_then(|member| member.invited_by_user_id)),
      user: map_auth_user_to_domain_user(user),
      role,
      status,
      direct_role: Some(role),
      ou_role: None,
      ou_names: Vec::new(),
      invite_id: Some(prior.and_then(|member| member.invite_id).unwrap_or_else(Uuid::new_v4)),
    };
    memberships.insert((workspace_id, user_id), member.clone());
    Ok(member)
  }

  async fn get_member(&self, workspace_id: WorkspaceId, user_id: UserId) -> AuthResult<Option<WorkspaceMember>> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    Ok(memberships.get(&(workspace_id, user_id)).cloned())
  }

  async fn get_member_by_invite_id(&self, invite_id: InviteLinkId) -> AuthResult<Option<WorkspaceMember>> {
    let memberships = self.memberships.read().expect("in-memory memberships lock poisoned");
    Ok(memberships.values().find(|m| m.invite_id == Some(invite_id)).cloned())
  }

  async fn delete_member(&self, workspace_id: WorkspaceId, user_id: UserId) -> AuthResult<()> {
    let mut memberships = self.memberships.write().expect("in-memory memberships lock poisoned");
    memberships.remove(&(workspace_id, user_id));
    Ok(())
  }

  async fn update_member_role(
    &self,
    workspace_id: WorkspaceId,
    user_id: UserId,
    role: WorkspaceRole,
  ) -> AuthResult<()> {
    let mut memberships = self.memberships.write().expect("in-memory memberships lock poisoned");
    if let Some(m) = memberships.get_mut(&(workspace_id, user_id)) {
      m.role = role;
    }
    Ok(())
  }

  async fn transfer_ownership(
    &self,
    workspace_id: WorkspaceId,
    current_owner_id: UserId,
    new_owner_id: UserId,
  ) -> AuthResult<()> {
    {
      let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");
      if let Some(ws) = workspaces.get_mut(&workspace_id) {
        ws.owner_user_id = Some(new_owner_id);
      }
    }

    self
      .update_member_role(workspace_id, current_owner_id, WorkspaceRole::Admin)
      .await?;
    self
      .update_member_role(workspace_id, new_owner_id, WorkspaceRole::Owner)
      .await?;

    Ok(())
  }

  async fn list_orphaned_workspaces(&self, skip: i64, take: i64) -> AuthResult<Vec<Workspace>> {
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    let mut orphaned: Vec<Workspace> = workspaces
      .values()
      .filter(|ws| ws.owner_user_id.is_none() && ws.deleted_at.is_none())
      .cloned()
      .collect();
    orphaned.sort_by_key(|workspace| std::cmp::Reverse(workspace.created_at));
    Ok(orphaned.into_iter().skip(skip as usize).take(take as usize).collect())
  }

  async fn count_orphaned_workspaces(&self) -> AuthResult<i64> {
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    Ok(
      workspaces
        .values()
        .filter(|ws| ws.owner_user_id.is_none() && ws.deleted_at.is_none())
        .count() as i64,
    )
  }

  async fn reassign_workspace_owner(&self, workspace_id: WorkspaceId, new_owner_id: UserId) -> AuthResult<()> {
    {
      let mut workspaces = self.workspaces.write().expect("in-memory workspaces lock poisoned");
      if let Some(ws) = workspaces.get_mut(&workspace_id) {
        ws.owner_user_id = Some(new_owner_id);
      }
    }
    self
      .add_or_update_member(
        workspace_id,
        new_owner_id,
        WorkspaceRole::Owner,
        MembershipStatus::Accepted,
        None,
      )
      .await?;
    Ok(())
  }

  async fn create_invite_link(
    &self,
    workspace_id: WorkspaceId,
    inviter_id: UserId,
    token_hash: &str,
    expire_at: DateTime<Utc>,
  ) -> AuthResult<WorkspaceInviteLink> {
    let link = WorkspaceInviteLink {
      id: Uuid::new_v4(),
      workspace_id,
      created_by_user_id: inviter_id,
      token_hash: token_hash.to_owned(),
      expires_at: Some(expire_at),
      revoked_at: None,
      created_at: Utc::now(),
    };
    let mut links = self.invite_links.write().expect("in-memory links lock poisoned");
    links.insert(link.workspace_id, link.clone());
    Ok(link)
  }

  async fn get_invite_link(&self, workspace_id: WorkspaceId) -> AuthResult<Option<WorkspaceInviteLink>> {
    let links = self.invite_links.read().expect("in-memory links lock poisoned");
    Ok(links.get(&workspace_id).cloned())
  }

  async fn get_invite_link_by_token(&self, token_hash: &str) -> AuthResult<Option<WorkspaceInviteLink>> {
    let links = self.invite_links.read().expect("in-memory links lock poisoned");
    Ok(links.values().find(|l| l.token_hash == token_hash).cloned())
  }

  async fn revoke_invite_link(&self, workspace_id: WorkspaceId) -> AuthResult<()> {
    let mut links = self.invite_links.write().expect("in-memory links lock poisoned");
    if let Some(link) = links.get_mut(&workspace_id) {
      link.revoked_at = Some(Utc::now());
    }
    Ok(())
  }

  async fn init_workspace_root_doc(
    &self,
    workspace_id: WorkspaceId,
    _user_id: UserId,
    _data: Vec<u8>,
  ) -> AuthResult<()> {
    let mut docs = self.docs.write().expect("in-memory docs lock poisoned");
    docs.insert(workspace_id, true);
    Ok(())
  }

  async fn workspace_root_doc_exists(&self, workspace_id: WorkspaceId) -> AuthResult<bool> {
    let docs = self.docs.read().expect("in-memory docs lock poisoned");
    Ok(docs.contains_key(&workspace_id))
  }

  /// In-memory implementation of `find_personal_workspace`.
  ///
  /// Returns the first active workspace owned by `user_id` (by insertion
  /// order). The in-memory test store does not model the persisted
  /// personal/user-owned classification.
  async fn find_personal_workspace(&self, user_id: UserId) -> AuthResult<Option<Workspace>> {
    let workspaces = self.workspaces.read().expect("in-memory workspaces lock poisoned");
    let found = workspaces
      .values()
      .find(|ws| ws.owner_user_id == Some(user_id) && ws.deleted_at.is_none())
      .cloned();
    Ok(found)
  }
}
