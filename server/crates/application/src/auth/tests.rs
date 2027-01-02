// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for authentication types, preferences, store, and service.

use super::preferences::{MAX_WORKBENCH_TOOL_LAYOUTS, MAX_WORKSPACE_DASHBOARD_LAYOUTS};
use super::service::CachedSessionSnapshot;
use super::*;
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{Duration, Utc};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::RwLock as TokioRwLock;
use uuid::Uuid;

use crate::ports::{
  BlobReadResponse, BlobStoragePort, MailPort, MultipartCompleteRequest, MultipartCreateRequest,
  MultipartCreateResponse, MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult, RedisPort,
};
use crate::workspace::WorkspaceStore;
use myoxus_domain::entities::{MembershipStatus, WorkspaceRole};

type PausedSetGate = (String, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

#[derive(Default)]
struct TestRedis {
  values: TokioRwLock<HashMap<String, String>>,
  scripted_gets: tokio::sync::Mutex<HashMap<String, VecDeque<PortResult<Option<String>>>>>,
  scripted_sets: tokio::sync::Mutex<VecDeque<bool>>,
  paused_set: tokio::sync::Mutex<Option<PausedSetGate>>,
}

impl TestRedis {
  async fn script_gets(&self, key: &str, values: impl IntoIterator<Item = Option<String>>) {
    self
      .scripted_gets
      .lock()
      .await
      .insert(key.to_string(), values.into_iter().map(Ok).collect());
  }

  async fn script_get_results(&self, key: &str, values: impl IntoIterator<Item = PortResult<Option<String>>>) {
    self
      .scripted_gets
      .lock()
      .await
      .insert(key.to_string(), values.into_iter().collect());
  }

  async fn script_sets(&self, succeeds: impl IntoIterator<Item = bool>) {
    self.scripted_sets.lock().await.extend(succeeds);
  }
}

#[async_trait]
impl RedisPort for TestRedis {
  async fn get_string(&self, key: &str) -> PortResult<Option<String>> {
    if let Some(value) = self
      .scripted_gets
      .lock()
      .await
      .get_mut(key)
      .and_then(VecDeque::pop_front)
    {
      return value;
    }
    Ok(self.values.read().await.get(key).cloned())
  }

  async fn set_string(&self, key: &str, value: &str, _ttl_seconds: Option<u64>) -> PortResult<()> {
    let paused = {
      let mut slot = self.paused_set.lock().await;
      if slot.as_ref().is_some_and(|entry| entry.0 == key) {
        slot.take()
      } else {
        None
      }
    };
    if let Some((_, started, resume)) = paused {
      started.notify_one();
      resume.notified().await;
    }
    if self
      .scripted_sets
      .lock()
      .await
      .pop_front()
      .is_some_and(|succeeds| !succeeds)
    {
      return Err(PortError::Transport("scripted Redis set failure".to_string()));
    }
    self.values.write().await.insert(key.to_string(), value.to_string());
    Ok(())
  }

  async fn compare_and_set(
    &self,
    key: &str,
    expected: Option<&str>,
    value: &str,
    _ttl_seconds: u64,
  ) -> PortResult<bool> {
    if self
      .scripted_sets
      .lock()
      .await
      .pop_front()
      .is_some_and(|succeeds| !succeeds)
    {
      return Err(PortError::Transport("scripted Redis set failure".into()));
    }
    let mut values = self.values.write().await;
    if values.get(key).map(String::as_str) != expected {
      return Ok(false);
    }
    values.insert(key.to_string(), value.to_string());
    Ok(true)
  }

  async fn delete_key(&self, key: &str) -> PortResult<()> {
    self.values.write().await.remove(key);
    Ok(())
  }
}

#[derive(Clone, Default)]
struct TestLogWriter(Arc<StdMutex<Vec<u8>>>);

impl Write for TestLogWriter {
  fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
    self.0.lock().expect("test log lock").extend_from_slice(buffer);
    Ok(buffer.len())
  }

  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }
}

impl<'writer> tracing_subscriber::fmt::MakeWriter<'writer> for TestLogWriter {
  type Writer = Self;

  fn make_writer(&'writer self) -> Self::Writer {
    self.clone()
  }
}

struct TestMail;

#[async_trait]
impl MailPort for TestMail {
  async fn send_template(&self, _mail: crate::ports::TemplateMail) -> PortResult<()> {
    Ok(())
  }
}

struct TestStorage;

#[async_trait]
impl BlobStoragePort for TestStorage {
  async fn write_blob(&self, _req: crate::ports::BlobWriteRequest) -> PortResult<()> {
    Ok(())
  }

  async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
    Err(PortError::NotFound(key.to_string()))
  }

  async fn delete_blob(&self, _key: &str) -> PortResult<()> {
    Ok(())
  }

  async fn put_avatar(&self, key: &str, _data: Bytes, _content_type: &str) -> PortResult<String> {
    Ok(key.to_string())
  }

  async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
    Err(PortError::NotFound(key.to_string()))
  }

  async fn delete_avatar(&self, _key: &str) -> PortResult<()> {
    Ok(())
  }

  async fn create_multipart_upload(&self, _req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
    Err(PortError::InvalidInput("not used".to_string()))
  }

  async fn create_multipart_part_url(&self, _req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
    Err(PortError::InvalidInput("not used".to_string()))
  }

  async fn complete_multipart_upload(&self, _req: MultipartCompleteRequest) -> PortResult<()> {
    Ok(())
  }

  async fn abort_multipart_upload(&self, _upload_id: Uuid) -> PortResult<()> {
    Ok(())
  }
}

fn build_service(store: Arc<dyn AuthStore>, redis: Arc<dyn RedisPort>) -> AuthService {
  AuthService::new(store, Arc::new(TestMail), Arc::new(TestStorage), 1_296_000, 604_800).with_session_cache(redis, 300)
}

#[derive(Default)]
struct RecordingSessionRevocationObserver {
  sessions: StdMutex<Vec<Uuid>>,
  users: StdMutex<Vec<(Uuid, Vec<Uuid>)>>,
}

impl SessionRevocationObserver for RecordingSessionRevocationObserver {
  fn session_revoked(&self, session_id: Uuid) {
    self.sessions.lock().expect("observer session lock").push(session_id);
  }

  fn user_sessions_revoked(&self, user_id: Uuid, session_ids: &[Uuid]) {
    self
      .users
      .lock()
      .expect("observer user lock")
      .push((user_id, session_ids.to_vec()));
  }
}

#[test]
fn user_preferences_patch_sets_resets_and_rejects_invalid_values() {
  let mut preferences = UserPreferences::default();
  let workspace = Uuid::new_v4();
  let other_workspace = Uuid::new_v4();
  let views = HashMap::from([(workspace, "gallery".into()), (other_workspace, "list".into())]);
  preferences
    .apply_patch(UserPreferencesPatch {
      template_catalog_views: Some(Some(views.clone())),
      ..Default::default()
    })
    .unwrap();
  // Invalid display choices must not partially replace this account's other scopes.
  assert!(
    preferences
      .apply_patch(UserPreferencesPatch {
        template_catalog_views: Some(Some(HashMap::from([(workspace, "unknown".into())]))),
        ..Default::default()
      })
      .is_err()
  );
  assert_eq!(preferences.template_catalog_views.as_ref(), Some(&views));
  assert_eq!(
    preferences
      .resolve(&UserPreferenceDefaults::default())
      .template_catalog_views,
    Some(views)
  );
  preferences
    .apply_patch(UserPreferencesPatch {
      template_catalog_views: Some(None),
      ..Default::default()
    })
    .unwrap();
  assert!(preferences.template_catalog_views.is_none());
  let resolved = preferences.resolve(&UserPreferenceDefaults::default());
  assert!(resolved.notify_created_documents);
  assert!(resolved.text_doc_show_ruler);
  assert!(resolved.text_doc_show_page_guides);
  preferences
    .apply_patch(UserPreferencesPatch {
      notify_created_documents: Some(Some(false)),
      text_doc_show_ruler: Some(Some(false)),
      text_doc_show_page_guides: Some(Some(false)),
      ..Default::default()
    })
    .unwrap();
  preferences.apply_patch(UserPreferencesPatch::default()).unwrap();
  let resolved = preferences.resolve(&UserPreferenceDefaults::default());
  assert!(!resolved.notify_created_documents);
  assert!(!resolved.text_doc_show_ruler);
  assert!(!resolved.text_doc_show_page_guides);
  preferences
    .apply_patch(UserPreferencesPatch {
      notify_created_documents: Some(None),
      text_doc_show_ruler: Some(None),
      text_doc_show_page_guides: Some(None),
      ..Default::default()
    })
    .unwrap();
  let resolved = preferences.resolve(&UserPreferenceDefaults::default());
  assert!(resolved.notify_created_documents);
  assert!(resolved.text_doc_show_ruler);
  assert!(resolved.text_doc_show_page_guides);
  let encoded = serde_json::to_value(&preferences).unwrap();
  assert!(encoded.get("notifyCreatedDocuments").is_none());
  assert!(encoded.get("textDocShowRuler").is_none());
  assert!(encoded.get("textDocShowPageGuides").is_none());
  preferences
    .apply_patch(UserPreferencesPatch {
      assistance_mode: Some(Some(AssistanceMode::Automatic)),
      locale: Some(Some("de".to_string())),
      timezone: Some(Some("Europe/Berlin".to_string())),
      date_format: Some(Some("day-month-year".to_string())),
      time_format: Some(Some("24-hour".to_string())),
      color_mode: Some(Some("dark".to_string())),
      telemetry_enabled: Some(Some(false)),
      ..Default::default()
    })
    .expect("valid preference patch");
  assert_eq!(preferences.locale.as_deref(), Some("de"));
  assert_eq!(preferences.timezone.as_deref(), Some("Europe/Berlin"));
  assert_eq!(preferences.date_format.as_deref(), Some("day-month-year"));
  assert_eq!(preferences.time_format.as_deref(), Some("24-hour"));
  assert_eq!(preferences.color_mode.as_deref(), Some("dark"));
  assert_eq!(preferences.telemetry_enabled, Some(false));
  let encoded = serde_json::to_value(&preferences).unwrap();
  assert_eq!(encoded["assistanceMode"], "automatic");
  assert!(serde_json::from_value::<UserPreferences>(serde_json::json!({"assistanceMode":"Automatic"})).is_err());
  assert_eq!(
    preferences
      .resolve(&UserPreferenceDefaults::default())
      .default_document_language,
    "de"
  );

  preferences
    .apply_patch(UserPreferencesPatch {
      color_mode: Some(None),
      ..Default::default()
    })
    .expect("reset removes the override");
  assert_eq!(preferences.color_mode, None);
  assert_eq!(
    preferences.resolve(&UserPreferenceDefaults::default()).color_mode,
    "system"
  );

  let error = preferences
    .apply_patch(UserPreferencesPatch {
      editor_font_size: Some(Some(40)),
      ..Default::default()
    })
    .expect_err("invalid preference must be rejected");
  assert!(matches!(error, AuthError::InvalidInput(_)));
  assert_eq!(preferences.editor_font_size, None);

  let error = preferences
    .apply_patch(UserPreferencesPatch {
      date_format: Some(Some("browser-magic".to_string())),
      ..Default::default()
    })
    .expect_err("unknown date format must be rejected");
  assert!(matches!(error, AuthError::InvalidInput(_)));

  let error = preferences
    .apply_patch(UserPreferencesPatch {
      timezone: Some(Some("Berlin local".to_string())),
      ..Default::default()
    })
    .expect_err("invalid timezone must be rejected");
  assert!(matches!(error, AuthError::InvalidInput(_)));
}

fn workbench_layout(
  workspace_id: Uuid,
  view_family: WorkbenchViewFamily,
  ordered_tool_ids: Vec<WorkbenchToolId>,
  visible_tool_ids: Vec<WorkbenchToolId>,
  collapsed_tool_ids: Vec<WorkbenchToolId>,
) -> WorkbenchToolLayout {
  WorkbenchToolLayout {
    workspace_id,
    view_family,
    ordered_tool_ids,
    visible_tool_ids,
    collapsed_tool_ids,
  }
}

#[test]
fn workbench_tool_layout_patch_sets_resets_and_preserves_missing_override() {
  use WorkbenchToolId::{Calendar, DocumentInfo, Outline};

  let workspace_id = Uuid::new_v4();
  let layout = workbench_layout(
    workspace_id,
    WorkbenchViewFamily::DocumentPage,
    vec![Outline, DocumentInfo, Calendar],
    vec![Outline, Calendar],
    vec![Calendar],
  );
  let mut preferences = UserPreferences::default();
  assert!(
    preferences
      .resolve(&UserPreferenceDefaults::default())
      .workbench_tool_layouts
      .is_none()
  );

  preferences
    .apply_patch(UserPreferencesPatch {
      workbench_tool_layouts: Some(Some(vec![layout.clone()])),
      ..Default::default()
    })
    .expect("valid Workbench layout");
  assert_eq!(preferences.workbench_tool_layouts, Some(vec![layout]));

  preferences
    .apply_patch(UserPreferencesPatch {
      workbench_tool_layouts: Some(None),
      ..Default::default()
    })
    .expect("reset removes every explicit Workbench layout");
  assert!(preferences.workbench_tool_layouts.is_none());
  assert!(
    preferences
      .resolve(&UserPreferenceDefaults::default())
      .workbench_tool_layouts
      .is_none()
  );
}

#[test]
fn workbench_tool_layout_validation_rejects_invalid_scopes_without_partial_write() {
  use WorkbenchToolId::{Calendar, DatabaseSettings, Outline};

  let workspace_id = Uuid::new_v4();
  let original = workbench_layout(
    workspace_id,
    WorkbenchViewFamily::DocumentPage,
    vec![Outline, Calendar],
    vec![Outline],
    vec![],
  );
  let mut preferences = UserPreferences {
    workbench_tool_layouts: Some(vec![original.clone()]),
    ..Default::default()
  };
  let invalid_layouts = [
    vec![
      original.clone(),
      workbench_layout(
        workspace_id,
        WorkbenchViewFamily::DocumentPage,
        vec![Outline],
        vec![],
        vec![],
      ),
    ],
    vec![workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentPage,
      vec![Outline, Outline],
      vec![Outline],
      vec![],
    )],
    vec![workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentPage,
      vec![DatabaseSettings],
      vec![],
      vec![],
    )],
    vec![workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentPage,
      vec![Outline],
      vec![Calendar],
      vec![],
    )],
    vec![workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentPage,
      vec![Outline],
      vec![Outline],
      vec![Calendar],
    )],
  ];

  for layouts in invalid_layouts {
    let error = preferences
      .apply_patch(UserPreferencesPatch {
        workbench_tool_layouts: Some(Some(layouts)),
        ..Default::default()
      })
      .expect_err("invalid Workbench layout must be rejected");
    assert!(matches!(error, AuthError::InvalidInput(_)));
    assert_eq!(preferences.workbench_tool_layouts, Some(vec![original.clone()]));
  }
}

#[test]
fn workbench_tool_layout_validation_covers_every_view_family() {
  use WorkbenchToolId::*;

  let workspace_id = Uuid::new_v4();
  let layouts = vec![
    workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentPage,
      vec![
        Outline,
        Links,
        Tags,
        DocumentInfo,
        LocalGraph,
        Calendar,
        Agenda,
        Activity,
        Comment,
        Chat,
        Export,
        Analytics,
        Presence,
        FindReplace,
        Styles,
        Review,
      ],
      vec![],
      vec![],
    ),
    workbench_layout(
      workspace_id,
      WorkbenchViewFamily::DocumentEdgeless,
      vec![
        Frame,
        Links,
        DocumentInfo,
        LocalGraph,
        Calendar,
        Agenda,
        Activity,
        Comment,
        Chat,
        Export,
        Analytics,
        Presence,
        FindReplace,
      ],
      vec![],
      vec![],
    ),
    workbench_layout(
      workspace_id,
      WorkbenchViewFamily::Journal,
      vec![
        Outline,
        Links,
        Tags,
        DocumentInfo,
        LocalGraph,
        Calendar,
        Agenda,
        Activity,
        Comment,
        Chat,
        Export,
        Analytics,
        Presence,
        FindReplace,
      ],
      vec![],
      vec![],
    ),
    workbench_layout(
      workspace_id,
      WorkbenchViewFamily::Database,
      vec![DatabaseSettings, Presence],
      vec![DatabaseSettings],
      vec![],
    ),
    workbench_layout(
      workspace_id,
      WorkbenchViewFamily::Graph,
      vec![GraphDetails],
      vec![GraphDetails],
      vec![],
    ),
  ];

  UserPreferences {
    workbench_tool_layouts: Some(layouts),
    ..Default::default()
  }
  .validate()
  .expect("the canonical view-family matrix must remain valid");
}

#[test]
fn workbench_tags_tool_is_limited_to_page_documents_and_journal() {
  use WorkbenchToolId::Tags;

  let workspace_id = Uuid::new_v4();
  for view_family in [WorkbenchViewFamily::DocumentPage, WorkbenchViewFamily::Journal] {
    UserPreferences {
      workbench_tool_layouts: Some(vec![workbench_layout(
        workspace_id,
        view_family,
        vec![Tags],
        vec![Tags],
        vec![],
      )]),
      ..Default::default()
    }
    .validate()
    .expect("Tags must be accepted for DocumentPage and Journal");
  }

  for view_family in [
    WorkbenchViewFamily::DocumentEdgeless,
    WorkbenchViewFamily::Database,
    WorkbenchViewFamily::Graph,
  ] {
    let error = UserPreferences {
      workbench_tool_layouts: Some(vec![workbench_layout(
        workspace_id,
        view_family,
        vec![Tags],
        vec![],
        vec![],
      )]),
      ..Default::default()
    }
    .validate()
    .expect_err("Tags must be rejected outside DocumentPage and Journal");
    assert!(matches!(error, AuthError::InvalidInput(_)));
  }
}

#[test]
fn workbench_links_and_local_graph_tools_are_scoped_to_documents_and_journal() {
  use WorkbenchToolId::{Links, LocalGraph};

  let workspace_id = Uuid::new_v4();
  for view_family in [
    WorkbenchViewFamily::DocumentPage,
    WorkbenchViewFamily::DocumentEdgeless,
    WorkbenchViewFamily::Journal,
  ] {
    UserPreferences {
      workbench_tool_layouts: Some(vec![workbench_layout(
        workspace_id,
        view_family,
        vec![Links, LocalGraph],
        vec![Links],
        vec![],
      )]),
      ..Default::default()
    }
    .validate()
    .expect("Links and LocalGraph must be accepted for document and journal families");
  }

  for view_family in [WorkbenchViewFamily::Database, WorkbenchViewFamily::Graph] {
    for tool in [Links, LocalGraph] {
      let error = UserPreferences {
        workbench_tool_layouts: Some(vec![workbench_layout(
          workspace_id,
          view_family,
          vec![tool],
          vec![],
          vec![],
        )]),
        ..Default::default()
      }
      .validate()
      .expect_err("Links and LocalGraph must be rejected for Database and Graph");
      assert!(matches!(error, AuthError::InvalidInput(_)));
    }
  }
}

#[test]
fn workbench_find_replace_tool_is_scoped_to_documents_and_journal() {
  use WorkbenchToolId::FindReplace;

  let workspace_id = Uuid::new_v4();
  for view_family in [
    WorkbenchViewFamily::DocumentPage,
    WorkbenchViewFamily::DocumentEdgeless,
    WorkbenchViewFamily::Journal,
  ] {
    UserPreferences {
      workbench_tool_layouts: Some(vec![workbench_layout(
        workspace_id,
        view_family,
        vec![FindReplace],
        vec![FindReplace],
        vec![],
      )]),
      ..Default::default()
    }
    .validate()
    .expect("FindReplace must be accepted for document and journal families");
  }

  for view_family in [WorkbenchViewFamily::Database, WorkbenchViewFamily::Graph] {
    let error = UserPreferences {
      workbench_tool_layouts: Some(vec![workbench_layout(
        workspace_id,
        view_family,
        vec![FindReplace],
        vec![],
        vec![],
      )]),
      ..Default::default()
    }
    .validate()
    .expect_err("FindReplace must be rejected for Database and Graph");
    assert!(matches!(error, AuthError::InvalidInput(_)));
  }
}

#[test]
fn workbench_tool_layout_validation_rejects_unbounded_scope_growth() {
  let layouts = (0..=MAX_WORKBENCH_TOOL_LAYOUTS)
    .map(|_| {
      workbench_layout(
        Uuid::new_v4(),
        WorkbenchViewFamily::Database,
        vec![WorkbenchToolId::DatabaseSettings],
        vec![],
        vec![],
      )
    })
    .collect();

  let error = UserPreferences {
    workbench_tool_layouts: Some(layouts),
    ..Default::default()
  }
  .validate()
  .expect_err("unbounded Workbench scope growth must be rejected");
  assert!(matches!(error, AuthError::InvalidInput(_)));
}

fn dashboard_layout(
  workspace_id: Uuid,
  ordered_dashlet_ids: Vec<WorkspaceDashboardDashletId>,
  dashlet_sizes: Vec<(WorkspaceDashboardDashletId, WorkspaceDashboardDashletSize)>,
) -> WorkspaceDashboardLayout {
  WorkspaceDashboardLayout {
    workspace_id,
    ordered_dashlet_ids,
    dashlet_sizes: dashlet_sizes
      .into_iter()
      .map(|(dashlet_id, size)| WorkspaceDashboardDashletSizeOverride { dashlet_id, size })
      .collect(),
    favorites_sort: None,
  }
}

#[test]
fn workspace_dashboard_layout_patch_sets_resets_and_rejects_invalid_candidates_atomically() {
  use WorkspaceDashboardDashletId::*;
  use WorkspaceDashboardDashletSize::*;

  let workspace_id = Uuid::new_v4();
  let valid = dashboard_layout(
    workspace_id,
    vec![Today, Activity, NewDocuments, Reminders, RecentlyEdited],
    vec![(Today, Wide), (Activity, Standard)],
  );
  let mut preferences = UserPreferences::default();
  preferences
    .apply_patch(UserPreferencesPatch {
      workspace_dashboard_layouts: Some(Some(vec![valid.clone()])),
      ..Default::default()
    })
    .expect("valid dashboard layout");
  assert_eq!(preferences.workspace_dashboard_layouts, Some(vec![valid.clone()]));

  for task_size in [Standard, Wide] {
    let mut candidate = UserPreferences::default();
    let layout = dashboard_layout(workspace_id, vec![Tasks], vec![(Tasks, task_size)]);
    candidate
      .apply_patch(UserPreferencesPatch {
        workspace_dashboard_layouts: Some(Some(vec![layout.clone()])),
        ..Default::default()
      })
      .expect("Tasks supports Standard and Wide");
    assert_eq!(candidate.workspace_dashboard_layouts, Some(vec![layout]));
  }

  for favorites_size in [Compact, Standard, Wide] {
    for sort in [
      WorkspaceDashboardFavoritesSort::TitleAsc,
      WorkspaceDashboardFavoritesSort::TitleDesc,
      WorkspaceDashboardFavoritesSort::Newest,
      WorkspaceDashboardFavoritesSort::Oldest,
    ] {
      let mut candidate = UserPreferences::default();
      let mut layout = dashboard_layout(workspace_id, vec![Favorites], vec![(Favorites, favorites_size)]);
      layout.favorites_sort = Some(sort);
      candidate
        .apply_patch(UserPreferencesPatch {
          workspace_dashboard_layouts: Some(Some(vec![layout.clone()])),
          ..Default::default()
        })
        .expect("Favorites supports Compact, Standard, Wide and all sort modes");
      assert_eq!(candidate.workspace_dashboard_layouts, Some(vec![layout.clone()]));
      let encoded = serde_json::to_value(&layout).expect("serialize dashboard layout");
      let decoded: WorkspaceDashboardLayout = serde_json::from_value(encoded).expect("roundtrip dashboard layout");
      assert_eq!(decoded, layout);
    }
  }

  let legacy_json = serde_json::json!({
    "workspaceId": workspace_id,
    "orderedDashletIds": ["today", "new-documents"],
    "dashletSizes": [{"dashletId": "new-documents", "size": "compact"}]
  });
  let legacy_layout: WorkspaceDashboardLayout =
    serde_json::from_value(legacy_json).expect("legacy JSONB without favoritesSort deserializes");
  assert_eq!(legacy_layout.favorites_sort, None);

  for invalid in [
    dashboard_layout(workspace_id, vec![Today, Today], vec![]),
    dashboard_layout(workspace_id, vec![Today], vec![(Activity, Standard)]),
    dashboard_layout(workspace_id, vec![Today], vec![(Today, Compact)]),
    dashboard_layout(workspace_id, vec![Tasks], vec![(Tasks, Compact)]),
    dashboard_layout(workspace_id, vec![Reminders], vec![(Reminders, Compact)]),
    dashboard_layout(workspace_id, vec![Activity], vec![(Activity, Compact)]),
    dashboard_layout(
      workspace_id,
      vec![Activity],
      vec![(Activity, Standard), (Activity, Wide)],
    ),
  ] {
    let error = preferences
      .apply_patch(UserPreferencesPatch {
        workspace_dashboard_layouts: Some(Some(vec![invalid])),
        ..Default::default()
      })
      .expect_err("invalid dashboard layout");
    assert!(matches!(error, AuthError::InvalidInput(_)));
    assert_eq!(
      preferences.workspace_dashboard_layouts,
      Some(vec![valid.clone()]),
      "candidate validation must not partially update the aggregate"
    );
  }

  let duplicate_workspace = vec![
    valid.clone(),
    dashboard_layout(workspace_id, vec![NewDocuments], vec![]),
  ];
  assert!(
    preferences
      .apply_patch(UserPreferencesPatch {
        workspace_dashboard_layouts: Some(Some(duplicate_workspace)),
        ..Default::default()
      })
      .is_err()
  );
  assert_eq!(preferences.workspace_dashboard_layouts, Some(vec![valid]));

  preferences
    .apply_patch(UserPreferencesPatch {
      workspace_dashboard_layouts: Some(None),
      ..Default::default()
    })
    .expect("dashboard reset");
  assert!(preferences.workspace_dashboard_layouts.is_none());
}

#[test]
fn workspace_dashboard_layout_validation_rejects_unbounded_workspace_growth() {
  let layouts = (0..=MAX_WORKSPACE_DASHBOARD_LAYOUTS)
    .map(|_| dashboard_layout(Uuid::new_v4(), vec![], vec![]))
    .collect();
  let error = UserPreferences {
    workspace_dashboard_layouts: Some(layouts),
    ..Default::default()
  }
  .validate()
  .expect_err("unbounded dashboard layouts");
  assert!(matches!(error, AuthError::InvalidInput(_)));
}

#[tokio::test]
async fn concurrent_preference_patches_preserve_unrelated_fields() {
  let store = Arc::new(InMemoryAuthStore::default());
  let user_id = store
    .fulfill_user("preference-race@example.test", Some("Preference owner"), None)
    .await
    .expect("create preference owner")
    .id;
  let workspace_id = Uuid::new_v4();
  let first = store.patch_user_preferences(
    user_id,
    UserPreferencesPatch {
      locale: Some(Some("de".to_string())),
      ..Default::default()
    },
  );
  let second = store.patch_user_preferences(
    user_id,
    UserPreferencesPatch {
      workbench_tool_layouts: Some(Some(vec![workbench_layout(
        workspace_id,
        WorkbenchViewFamily::Database,
        vec![WorkbenchToolId::DatabaseSettings],
        vec![WorkbenchToolId::DatabaseSettings],
        vec![],
      )])),
      ..Default::default()
    },
  );
  let (first_result, second_result) = tokio::join!(first, second);
  first_result.expect("locale patch");
  second_result.expect("Workbench patch");

  let record = store.get_user_preferences(user_id).await.expect("stored preferences");
  assert_eq!(record.values.locale.as_deref(), Some("de"));
  assert_eq!(record.values.workbench_tool_layouts.as_ref().map(Vec::len), Some(1));
}

#[test]
fn hotkey_preferences_patch_validates_and_resolves_defaults() {
  let mut prefs = UserPreferences::default();
  let effective_default = prefs.resolve(&UserPreferenceDefaults::default());
  assert_eq!(effective_default.keymap_preset, "default");
  assert!(effective_default.hotkey_overrides.is_empty());

  let mut overrides = std::collections::BTreeMap::new();
  overrides.insert("myoxus:goto-graph".to_string(), Some("$mod+Shift+G".to_string()));
  overrides.insert("myoxus:today-journal".to_string(), None);

  prefs
    .apply_patch(UserPreferencesPatch {
      keymap_preset: Some(Some("obsidian".to_string())),
      hotkey_overrides: Some(Some(overrides.clone())),
      ..Default::default()
    })
    .expect("valid keymap and hotkey overrides");
  let effective = prefs.resolve(&UserPreferenceDefaults::default());
  assert_eq!(effective.keymap_preset, "obsidian");
  assert_eq!(effective.hotkey_overrides, overrides);

  assert!(
    prefs
      .apply_patch(UserPreferencesPatch {
        keymap_preset: Some(Some("vim".to_string())),
        ..Default::default()
      })
      .is_err(),
    "unsupported keymap preset must fail closed"
  );

  let mut invalid = std::collections::BTreeMap::new();
  invalid.insert(" ".to_string(), Some("$mod+K".to_string()));
  assert!(
    prefs
      .apply_patch(UserPreferencesPatch {
        hotkey_overrides: Some(Some(invalid)),
        ..Default::default()
      })
      .is_err(),
    "empty command id must fail closed"
  );
}

#[tokio::test]
async fn email_confirmation_refreshes_an_existing_cached_browser_session() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("verify-cache@example.test", None, None)
    .await
    .unwrap();
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .unwrap();
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .unwrap()
      .unwrap()
      .user
      .email_verified_at
      .is_none()
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .unwrap()
      .is_some()
  );
  store
    .create_verification_token(
      Some(user.id),
      "VerifyEmail",
      "confirm-cache",
      None,
      Utc::now() + Duration::minutes(30),
      None,
    )
    .await
    .unwrap();
  service.verify_email(user.id, "confirm-cache").await.unwrap();
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .unwrap()
      .unwrap()
      .user
      .email_verified_at
      .is_some()
  );
  assert!(
    store
      .get_session(session.id)
      .await
      .unwrap()
      .unwrap()
      .revoked_at
      .is_none()
  );
  assert!(matches!(
    service.verify_email(user.id, "confirm-cache").await,
    Err(AuthError::InvalidToken)
  ));
}

#[tokio::test]
async fn overlapping_session_mutations_cannot_unblock_another_owner() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store, redis.clone());
  let user = Uuid::new_v4();
  let first = service.begin_global_session_revoke(user).await.expect("claim epoch");
  assert!(service.begin_global_session_revoke(user).await.is_err());
  // Model expiry and replacement while the earlier operation is delayed.
  redis
    .delete_key(&AuthService::user_session_epoch_key(user))
    .await
    .expect("expire old fence");
  let second = service.begin_global_session_revoke(user).await.expect("new owner");
  assert!(
    service
      .rollback_global_session_revoke(user, first.as_deref())
      .await
      .is_err()
  );
  assert_eq!(
    redis
      .get_string(&AuthService::user_session_epoch_key(user))
      .await
      .expect("still blocked"),
    second
  );
  service
    .rollback_global_session_revoke(user, second.as_deref())
    .await
    .expect("owner releases epoch");
}

#[tokio::test]
async fn single_revoke_fences_a_late_cache_fill_and_preserves_other_sessions() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("revoke-race@example.test", None, None)
    .await
    .expect("user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("session");
  let other = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("other session");
  let key = AuthService::session_cache_key(session.id);
  let started = Arc::new(tokio::sync::Notify::new());
  let resume = Arc::new(tokio::sync::Notify::new());
  *redis.paused_set.lock().await = Some((key.clone(), started.clone(), resume.clone()));
  let reader = tokio::spawn({
    let service = service.clone();
    async move { service.get_session_snapshot(session.id).await }
  });
  started.notified().await;
  let commit = service
    .revoke_sessions(SessionRevocationTarget::Session(session.id))
    .await
    .expect("revoke");
  assert_eq!(commit.sessions, vec![(session.id, user.id)]);
  resume.notify_one();
  assert!(reader.await.expect("reader task").expect("snapshot").is_none());
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("revoked read")
      .is_none()
  );
  assert!(
    service
      .get_session_snapshot(other.id)
      .await
      .expect("untargeted read")
      .is_some()
  );
  assert!(redis.get_string(&key).await.expect("late cache entry").is_none());
  assert!(
    service
      .revoke_sessions(SessionRevocationTarget::Session(session.id))
      .await
      .expect("repeat revoke")
      .revoked_count
      == 0
  );
}

#[tokio::test]
async fn email_change_rejects_invalid_tokens_and_fences_late_cache_refill() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("old-email@example.test", None, None)
    .await
    .expect("user");
  let peer = store
    .fulfill_user("occupied-email@example.test", None, None)
    .await
    .expect("peer");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("session");
  let token = "email-change-test-token";
  store
    .create_verification_token(
      Some(user.id),
      "VerifyEmail",
      token,
      None,
      Utc::now() + chrono::Duration::hours(1),
      None,
    )
    .await
    .expect("token");
  assert!(matches!(
    service.change_email(user.id, "missing", "new@example.test").await,
    Err(AuthError::InvalidToken)
  ));
  assert!(matches!(
    service.change_email(user.id, token, &peer.email).await,
    Err(AuthError::ActionForbidden)
  ));
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("preserved session")
      .is_some()
  );
  assert!(
    store
      .get_verification_token(token)
      .await
      .expect("token")
      .expect("exists")
      .used_at
      .is_none()
  );
  service.invalidate_session_cache(session.id).await;
  let key = AuthService::session_cache_key(session.id);
  let started = Arc::new(tokio::sync::Notify::new());
  let resume = Arc::new(tokio::sync::Notify::new());
  *redis.paused_set.lock().await = Some((key, started.clone(), resume.clone()));
  let reader = tokio::spawn({
    let service = service.clone();
    async move { service.get_session_snapshot(session.id).await }
  });
  started.notified().await;
  let updated = service
    .change_email(user.id, token, "new-email%40example.test")
    .await
    .expect("change email");
  assert_eq!(updated.email, "new-email@example.test");
  assert!(updated.email_verified_at.is_some());
  resume.notify_one();
  assert!(reader.await.expect("reader").expect("late read").is_none());
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("revoked")
      .is_none()
  );
  assert!(
    store
      .get_session(session.id)
      .await
      .expect("DB")
      .expect("session")
      .revoked_at
      .is_some()
  );
  assert!(
    store
      .get_verification_token(token)
      .await
      .expect("token")
      .expect("exists")
      .used_at
      .is_some()
  );
  assert!(matches!(
    service.change_email(user.id, token, "another@example.test").await,
    Err(AuthError::InvalidToken)
  ));
  assert_eq!(
    store
      .get_user_by_id(user.id)
      .await
      .expect("user")
      .expect("exists")
      .email,
    updated.email
  );
}

#[tokio::test]
async fn auth_service_session_cache_stores_snapshot_and_invalidates_on_sign_out() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let observer = Arc::new(RecordingSessionRevocationObserver::default());
  let service = build_service(store.clone(), redis.clone()).with_session_revocation_observer(observer.clone());
  let now = Utc::now();

  let user = store
    .fulfill_user("cache-user@example.com", Some("Cache User"), None)
    .await
    .expect("create user");
  let session = store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id: user.id,
      csrf_token: "csrf".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: now + Duration::hours(1),
      refresh_after: now + Duration::minutes(30),
      created_at: now,
    })
    .await
    .expect("create session");

  let snapshot = service.get_session_snapshot(session.id).await.expect("snapshot");
  assert!(snapshot.is_some());
  let cache_key = AuthService::session_cache_key(session.id);
  assert!(
    redis.get_string(&cache_key).await.expect("redis get").is_some(),
    "snapshot should be cached"
  );

  service.sign_out(session.id).await.expect("sign out");
  assert!(
    redis.get_string(&cache_key).await.expect("redis get").is_none(),
    "cache entry must be removed on sign out"
  );
  assert_eq!(
    observer.sessions.lock().expect("observer session lock").as_slice(),
    &[session.id],
    "the observer runs only after the session revoke succeeds"
  );
}

#[tokio::test]
async fn password_reset_atomically_revokes_sessions_and_invalidates_cached_snapshots() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let observer = Arc::new(RecordingSessionRevocationObserver::default());
  let service = build_service(store.clone(), redis.clone()).with_session_revocation_observer(observer.clone());
  let now = Utc::now();
  let user = store
    .fulfill_user("reset-cache@example.com", Some("Reset Cache"), None)
    .await
    .expect("create user");
  let session = store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id: user.id,
      csrf_token: "csrf-reset".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: now + Duration::hours(1),
      refresh_after: now + Duration::minutes(30),
      created_at: now,
    })
    .await
    .expect("create session");
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime cache")
      .is_some()
  );

  let link = service
    .create_password_reset_link(user.id, "https://workspace.example.test", None)
    .await
    .expect("reset link");
  let token = url::Url::parse(&link.url)
    .expect("link URL")
    .query_pairs()
    .find(|(key, _)| key == "token")
    .map(|(_, value)| value.into_owned())
    .expect("token");
  service
    .change_password(&token, "new-secure-password")
    .await
    .expect("password reset");

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("revoked snapshot lookup")
      .is_none(),
    "a cache hit must not resurrect a session revoked by password reset"
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .expect("cache lookup")
      .is_none()
  );
  assert!(
    redis
      .get_string(&AuthService::user_session_epoch_key(user.id))
      .await
      .expect("epoch lookup")
      .is_some_and(|epoch| epoch.starts_with("active:")),
    "global revoke must establish a durable user epoch"
  );
  assert!(matches!(
    service.change_password(&token, "another-password").await,
    Err(AuthError::InvalidToken)
  ));
  let changed_user = store.get_user_by_id(user.id).await.expect("user lookup").expect("user");
  assert!(verify_password_hash(
    changed_user.password_hash.as_deref().expect("password hash"),
    "new-secure-password"
  ));
  assert_eq!(
    observer.users.lock().expect("observer user lock").as_slice(),
    &[(user.id, vec![session.id])],
    "global revocation must expose the committed session set exactly once"
  );
}

#[tokio::test]
async fn session_snapshot_is_rejected_when_user_epoch_rotates_during_database_read() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let now = Utc::now();
  let user = store
    .fulfill_user("reset-race@example.com", Some("Reset Race"), None)
    .await
    .expect("create user");
  let session = store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id: user.id,
      csrf_token: "csrf-reset-race".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: now + Duration::hours(1),
      refresh_after: now + Duration::minutes(30),
      created_at: now,
    })
    .await
    .expect("create session");
  let epoch_key = AuthService::user_session_epoch_key(user.id);
  redis
    .script_gets(
      &epoch_key,
      [
        Some("active:before-reset".to_string()),
        Some("active:after-reset".to_string()),
      ],
    )
    .await;

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("snapshot lookup")
      .is_none(),
    "an epoch rotation during the DB read must reject the stale snapshot"
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .expect("cache lookup")
      .is_none(),
    "the stale snapshot must never reach Redis"
  );
}

#[tokio::test]
async fn blocked_user_epoch_rejects_database_snapshot_until_reset_finishes() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("reset-blocked@example.com", Some("Reset Blocked"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");
  redis
    .set_string(
      &AuthService::user_session_epoch_key(user.id),
      "blocked:unfinished-reset",
      Some(300),
    )
    .await
    .expect("blocked epoch");

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("snapshot lookup")
      .is_none(),
    "an in-progress or interrupted reset must block session authentication"
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .expect("cache lookup")
      .is_none()
  );
}

#[tokio::test]
async fn session_snapshot_fails_closed_when_epoch_cannot_be_read() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("reset-epoch-read@example.com", Some("Reset Epoch Read"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime snapshot cache")
      .is_some()
  );

  let epoch_key = AuthService::user_session_epoch_key(user.id);
  redis
    .script_get_results(
      &epoch_key,
      [
        Err(PortError::Transport("scripted epoch read failure".to_string())),
        Err(PortError::Transport("scripted epoch read failure".to_string())),
      ],
    )
    .await;

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("snapshot lookup")
      .is_none(),
    "an unavailable epoch barrier must never fall through to a stale DB snapshot"
  );
}

#[tokio::test]
async fn committed_password_reset_stays_safe_when_active_epoch_rotation_fails() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let now = Utc::now();
  let user = store
    .fulfill_user("reset-epoch-write@example.com", Some("Reset Epoch Write"), None)
    .await
    .expect("create user");
  let session = store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id: user.id,
      csrf_token: "csrf-reset-epoch-write".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: now + Duration::hours(1),
      refresh_after: now + Duration::minutes(30),
      created_at: now,
    })
    .await
    .expect("create session");
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime snapshot cache")
      .is_some()
  );
  let link = service
    .create_password_reset_link(user.id, "https://workspace.example.test", None)
    .await
    .expect("reset link");
  let token = url::Url::parse(&link.url)
    .expect("link URL")
    .query_pairs()
    .find(|(key, _)| key == "token")
    .map(|(_, value)| value.into_owned())
    .expect("token");

  // The pre-commit block succeeds; all three post-commit activation retries
  // fail. This is the only cross-store failure window after the SQL commit.
  redis.script_sets([true, false, false, false]).await;
  service
    .change_password(&token, "new-password-after-redis-failure")
    .await
    .expect("the committed reset remains successful");

  let changed_user = store.get_user_by_id(user.id).await.expect("user lookup").expect("user");
  assert!(verify_password_hash(
    changed_user.password_hash.as_deref().expect("password hash"),
    "new-password-after-redis-failure"
  ));
  assert!(matches!(
    service.change_password(&token, "must-not-be-used").await,
    Err(AuthError::InvalidToken)
  ));
  assert!(
    redis
      .get_string(&AuthService::user_session_epoch_key(user.id))
      .await
      .expect("epoch lookup")
      .is_some_and(|epoch| epoch.starts_with("blocked:")),
    "failed activation must preserve the pre-commit fail-closed epoch"
  );
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("revoked snapshot lookup")
      .is_none(),
    "the revoked session must not authenticate after the Redis write failure"
  );
}

#[tokio::test]
async fn cached_session_is_rejected_immediately_after_ban() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("suspend-cached@example.com", Some("Suspend Cached"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime cache")
      .is_some()
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .expect("cache lookup")
      .is_some()
  );

  service.suspend_user(user.id, Utc::now()).await.expect("suspend user");

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("cached session lookup")
      .is_none(),
    "a cached session must be rejected immediately after suspension"
  );
  assert!(
    redis
      .get_string(&AuthService::session_cache_key(session.id))
      .await
      .expect("cache lookup")
      .is_none(),
    "suspension must invalidate the cached snapshot"
  );
}

#[tokio::test]
async fn cached_disabled_user_snapshot_is_rejected_even_if_invalidation_misses() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("suspend-cached-guard@example.com", Some("Suspend Cached Guard"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");

  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime cache")
      .is_some()
  );
  let cache_key = AuthService::session_cache_key(session.id);
  let cached = redis
    .get_string(&cache_key)
    .await
    .expect("cache lookup")
    .expect("snapshot must be cached");
  let mut envelope: CachedSessionSnapshot = serde_json::from_str(&cached).expect("cache envelope");
  envelope.snapshot.user.disabled = true;
  redis
    .set_string(
      &cache_key,
      &serde_json::to_string(&envelope).expect("encode disabled envelope"),
      None,
    )
    .await
    .expect("overwrite cache with disabled snapshot");

  assert!(
    service.load_cached_session_snapshot(session.id).await.is_none(),
    "a disabled user must never authenticate from a cached snapshot"
  );
  assert!(
    redis
      .get_string(&cache_key)
      .await
      .expect("cache lookup after rejection")
      .is_none(),
    "a rejected disabled snapshot must be invalidated"
  );
}

#[tokio::test]
async fn uncached_session_is_rejected_immediately_after_ban() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let service = build_service(store.clone(), Arc::new(TestRedis::default()));
  let user = store
    .fulfill_user("suspend-uncached@example.com", Some("Suspend Uncached"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");

  service.suspend_user(user.id, Utc::now()).await.expect("suspend user");
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("uncached session lookup")
      .is_none(),
    "an uncached session must be rejected immediately after suspension"
  );
}

#[tokio::test]
async fn admin_role_refresh_fences_late_fills_retains_credentials_and_never_notifies_revocation() {
  let store = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let observer = Arc::new(RecordingSessionRevocationObserver::default());
  let service = build_service(store.clone(), redis.clone()).with_session_revocation_observer(observer.clone());
  let user = store
    .fulfill_user("role-cache@example.test", Some("Role cache"), None)
    .await
    .unwrap();
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .unwrap();
  service.set_user_admin_role(user.id, true).await.unwrap();
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .unwrap()
      .unwrap()
      .user
      .is_admin
  );
  let key = AuthService::session_cache_key(session.id);
  redis.delete_key(&key).await.unwrap();
  let started = Arc::new(tokio::sync::Notify::new());
  let resume = Arc::new(tokio::sync::Notify::new());
  *redis.paused_set.lock().await = Some((key.clone(), started.clone(), resume.clone()));
  let reader = service.clone();
  let fill = tokio::spawn(async move { reader.get_session_snapshot(session.id).await });
  tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
    .await
    .expect("fill reaches Redis write");
  let commit = service.set_user_admin_role(user.id, false).await.unwrap();
  assert!(commit.previous_is_admin && !commit.is_admin);
  assert_eq!(commit.session_ids, vec![session.id]);
  resume.notify_one();
  assert!(
    fill.await.unwrap().unwrap().is_none(),
    "a fill crossing the role commit is not accepted"
  );
  assert!(
    redis.get_string(&key).await.unwrap().is_none(),
    "late old-role fill is removed"
  );
  assert!(
    !service
      .get_session_snapshot(session.id)
      .await
      .unwrap()
      .unwrap()
      .user
      .is_admin
  );
  assert_eq!(
    store.get_session(session.id).await.unwrap().unwrap().expires_at,
    session.expires_at
  );
  assert!(
    store
      .get_session(session.id)
      .await
      .unwrap()
      .unwrap()
      .revoked_at
      .is_none()
  );
  assert!(observer.sessions.lock().unwrap().is_empty());
  assert!(observer.users.lock().unwrap().is_empty());
  redis.script_sets([true, false, false, false]).await;
  let committed = service
    .set_user_admin_role(user.id, true)
    .await
    .expect("known role commit survives Redis failure");
  assert!(committed.is_admin);
  assert!(store.get_user_by_id(user.id).await.unwrap().unwrap().is_admin);
  assert!(
    service.get_session_snapshot(session.id).await.unwrap().is_none(),
    "failed activation stays fail-closed"
  );
  assert!(
    store
      .get_session(session.id)
      .await
      .unwrap()
      .unwrap()
      .revoked_at
      .is_none()
  );
  assert!(observer.users.lock().unwrap().is_empty());
  let missing = Uuid::new_v4();
  assert!(matches!(
    service.set_user_admin_role(missing, true).await,
    Err(AuthError::NotFound(_))
  ));
  assert!(
    redis
      .get_string(&AuthService::user_session_epoch_key(missing))
      .await
      .unwrap()
      .is_some_and(|epoch| epoch.starts_with("active:")),
    "rollback restores the epoch"
  );
}

#[tokio::test]
async fn account_deletion_fences_late_fills_and_notifies_captured_sessions_after_known_commit() {
  for activation_fails in [false, true] {
    let store = Arc::new(InMemoryAuthStore::default());
    let redis = Arc::new(TestRedis::default());
    let observer = Arc::new(RecordingSessionRevocationObserver::default());
    let service = build_service(store.clone(), redis.clone()).with_session_revocation_observer(observer.clone());
    let user = store
      .fulfill_user("delete-cache@example.test", Some("Deleted account"), None)
      .await
      .unwrap();
    let survivor = store
      .fulfill_user("delete-survivor@example.test", None, None)
      .await
      .unwrap();
    let sole = store
      .create_workspace(user.id, crate::workspace::WorkspaceName::parse("Sole").unwrap())
      .await
      .unwrap();
    let shared = store
      .create_workspace(user.id, crate::workspace::WorkspaceName::parse("Shared").unwrap())
      .await
      .unwrap();
    store.init_workspace_root_doc(sole.id, user.id, vec![]).await.unwrap();
    store.init_workspace_root_doc(shared.id, user.id, vec![]).await.unwrap();
    store
      .add_or_update_member(
        shared.id,
        survivor.id,
        WorkspaceRole::Admin,
        MembershipStatus::Accepted,
        Some(user.id),
      )
      .await
      .unwrap();
    let session = service
      .create_user_session(
        user.id,
        SessionContext {
          user_agent: None,
          ip_address: None,
        },
      )
      .await
      .unwrap();
    let old_app = service.request_open_app_sign_in_code(user.id).await.unwrap();
    let old_reset = Uuid::new_v4().to_string();
    store
      .create_verification_token(
        Some(user.id),
        "ChangePassword",
        &old_reset,
        Some(&user.email),
        Utc::now() + chrono::Duration::hours(1),
        None,
      )
      .await
      .unwrap();
    let old_otp_token = store
      .create_verification_token(
        Some(user.id),
        "SignIn",
        &Uuid::new_v4().to_string(),
        Some(&user.email),
        Utc::now() + chrono::Duration::hours(1),
        None,
      )
      .await
      .unwrap();
    store
      .upsert_magic_link_otp(MagicLinkOtp {
        email: user.email.clone(),
        otp: "123456".into(),
        verification_token_id: old_otp_token.id,
        client_nonce: None,
        expires_at: Utc::now() + chrono::Duration::hours(1),
      })
      .await
      .unwrap();
    assert!(service.get_session_snapshot(session.id).await.unwrap().is_some());
    let key = AuthService::session_cache_key(session.id);
    redis.delete_key(&key).await.unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    *redis.paused_set.lock().await = Some((key.clone(), started.clone(), resume.clone()));
    let reader = service.clone();
    let fill = tokio::spawn(async move { reader.get_session_snapshot(session.id).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
      .await
      .expect("fill reaches write");
    if activation_fails {
      redis.script_sets([true, false, false, false]).await;
    }
    let commit = service
      .delete_account_with_commit(user.id)
      .await
      .expect("known deletion succeeds despite post-commit cache failure");
    resume.notify_one();
    assert!(
      fill.await.unwrap().unwrap().is_none(),
      "a fill crossing deletion never returns the old identity"
    );
    assert!(
      redis.get_string(&key).await.unwrap().is_none(),
      "late deleted-user fill is evicted"
    );
    assert_eq!(commit.user.id, user.id);
    assert!(commit.user.email.is_empty());
    assert!(commit.user.avatar_url.is_none());
    let retained = store.get_historical_profile(user.id).await.unwrap().unwrap();
    assert_eq!(retained.name, user.name);
    assert!(retained.email.is_empty() && retained.avatar_url.is_none());
    assert!(matches!(
      store.set_user_disabled(user.id, false).await,
      Err(AuthError::NotFound(_))
    ));
    assert!(matches!(
      store
        .commit_password_update(user.id, "never restored".into(), Utc::now())
        .await,
      Err(AuthError::NotFound(_))
    ));
    assert!(matches!(
      store.commit_user_admin_role(user.id, true).await,
      Err(AuthError::NotFound(_))
    ));
    assert!(matches!(
      store
        .set_user_feature_override(user.id, "unlimited_copilot", true, "test")
        .await,
      Err(AuthError::NotFound(_))
    ));
    assert_eq!(commit.revoked_session_ids, vec![session.id]);
    assert!(store.get_user_by_id(user.id).await.unwrap().is_none());
    assert!(store.get_user_by_email(&user.email).await.unwrap().is_none());
    assert!(store.get_session(session.id).await.unwrap().is_none());
    assert!(service.get_session_snapshot(session.id).await.unwrap().is_none());
    assert_eq!(*observer.users.lock().unwrap(), vec![(user.id, vec![session.id])]);
    assert!(store.get_workspace(sole.id).await.unwrap().is_none());
    assert!(!store.workspace_root_doc_exists(sole.id).await.unwrap());
    assert_eq!(
      store.get_workspace(shared.id).await.unwrap().unwrap().owner_user_id,
      None
    );
    assert!(store.workspace_root_doc_exists(shared.id).await.unwrap());
    assert_eq!(
      store
        .get_member(shared.id, survivor.id)
        .await
        .unwrap()
        .unwrap()
        .invited_by_user_id,
      Some(user.id)
    );
    assert!(store.list_user_workspaces(user.id).await.unwrap().is_empty());
    let new_user = store.fulfill_user(&user.email, Some("New signup"), None).await.unwrap();
    assert_ne!(new_user.id, user.id);
    assert!(store.list_user_workspaces(new_user.id).await.unwrap().is_empty());
    assert!(
      store
        .get_user_feature_override(new_user.id, "manager")
        .await
        .unwrap()
        .is_none()
    );
    assert!(matches!(
      service.open_app_sign_in(&old_app).await,
      Err(AuthError::InvalidToken)
    ));
    assert!(matches!(
      service.change_password(&old_reset, "New-password-2026!").await,
      Err(AuthError::InvalidToken)
    ));
    assert!(matches!(
      service.consume_magic_link_otp(&user.email, "123456", None).await,
      Err(AuthError::InvalidToken)
    ));
    assert!(
      store
        .fulfill_user(&format!("deleted:{}", user.id), None, None)
        .await
        .is_err()
    );
    assert!(matches!(
      store
        .update_user(
          user.id,
          UpdateAuthUser {
            name: Some(Some("restored".into())),
            ..Default::default()
          }
        )
        .await,
      Err(AuthError::NotFound(_))
    ));
    assert!(matches!(
      store.set_email_verified(user.id, Utc::now()).await,
      Err(AuthError::NotFound(_))
    ));
    assert!(
      store
        .add_or_update_member(
          shared.id,
          user.id,
          WorkspaceRole::Admin,
          MembershipStatus::Accepted,
          None
        )
        .await
        .is_err()
    );
    let epoch = redis
      .get_string(&AuthService::user_session_epoch_key(user.id))
      .await
      .unwrap()
      .unwrap();
    assert_eq!(epoch.starts_with("blocked:"), activation_fails);
    let missing = Uuid::new_v4();
    assert!(matches!(
      service.delete_account(missing).await,
      Err(AuthError::NotFound(_))
    ));
    assert!(
      redis
        .get_string(&AuthService::user_session_epoch_key(missing))
        .await
        .unwrap()
        .unwrap()
        .starts_with("active:"),
      "failed deletion restores the epoch"
    );
    assert_eq!(
      observer.users.lock().unwrap().len(),
      1,
      "missing target has no revocation side effect"
    );
  }
}

#[tokio::test]
async fn post_commit_epoch_failure_remains_blocked() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let redis = Arc::new(TestRedis::default());
  let service = build_service(store.clone(), redis.clone());
  let user = store
    .fulfill_user("suspend-epoch-failure@example.com", Some("Suspend Epoch Failure"), None)
    .await
    .expect("create user");
  let session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("prime cache")
      .is_some()
  );

  // The first write blocks the epoch; all post-commit activation retries fail.
  redis.script_sets([true, false, false, false]).await;
  service
    .suspend_user(user.id, Utc::now())
    .await
    .expect("database suspension remains committed");

  assert!(
    redis
      .get_string(&AuthService::user_session_epoch_key(user.id))
      .await
      .expect("epoch lookup")
      .is_some_and(|epoch| epoch.starts_with("blocked:")),
    "a failed post-commit epoch rotation must remain fail-closed"
  );
  assert!(
    service
      .get_session_snapshot(session.id)
      .await
      .expect("snapshot lookup")
      .is_none()
  );
  assert!(
    store
      .get_user_by_id(user.id)
      .await
      .expect("user lookup")
      .unwrap()
      .disabled
  );
}

#[tokio::test]
async fn enable_user_does_not_revive_old_credentials() {
  let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
  let service = build_service(store.clone(), Arc::new(TestRedis::default()));
  let user = store
    .fulfill_user("suspend-enable@example.com", Some("Suspend Enable"), None)
    .await
    .expect("create user");
  let old_session = service
    .create_user_session(
      user.id,
      SessionContext {
        user_agent: None,
        ip_address: None,
      },
    )
    .await
    .expect("create session");

  service.suspend_user(user.id, Utc::now()).await.expect("suspend user");
  store.set_user_disabled(user.id, false).await.expect("enable user");

  assert!(
    service
      .get_session_snapshot(old_session.id)
      .await
      .expect("old session lookup")
      .is_none()
  );
  assert!(
    service
      .create_user_session(
        user.id,
        SessionContext {
          user_agent: None,
          ip_address: None,
        },
      )
      .await
      .is_ok(),
    "enabling a user must permit only newly created sessions"
  );
}

#[test]
fn password_reset_tracing_excludes_callback_link_token_and_password_values() {
  let writer = TestLogWriter::default();
  // Keep two interested dispatchers registered. With only one scoped
  // dispatcher, tracing-core computes newly registered callsite interest
  // from the current thread's default; a parallel auth test without a
  // subscriber could therefore disable the production callsite mid-test.
  let _interest_guard = tracing::Dispatch::new(
    tracing_subscriber::fmt()
      .with_ansi(false)
      .without_time()
      .with_max_level(tracing::Level::TRACE)
      .with_writer(writer.clone())
      .finish(),
  );
  let subscriber = tracing_subscriber::fmt()
    .with_ansi(false)
    .without_time()
    .with_max_level(tracing::Level::TRACE)
    .with_writer(writer.clone())
    .finish();
  let dispatch = tracing::Dispatch::new(subscriber);
  let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .expect("test runtime");
  let callback_sentinel = "callback-secret-sentinel";
  let password_sentinel = "password-secret-sentinel";
  let (link, token) = tracing::dispatcher::with_default(&dispatch, || {
    tracing::callsite::rebuild_interest_cache();
    tracing::info!("password-reset tracing test collector active");
    runtime.block_on(async {
      let store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
      let service = build_service(store.clone(), Arc::new(TestRedis::default()));
      let user = store
        .fulfill_user("reset-log@example.com", Some("Reset Log"), None)
        .await
        .expect("create user");
      let link = service
        .create_password_reset_link(
          user.id,
          "https://workspace.example.test",
          Some(&format!("/auth/changePassword?returnTo={callback_sentinel}")),
        )
        .await
        .expect("reset link");
      let token = url::Url::parse(&link.url)
        .expect("link URL")
        .query_pairs()
        .find(|(key, _)| key == "token")
        .map(|(_, value)| value.into_owned())
        .expect("token");

      service
        .change_password(&token, password_sentinel)
        .await
        .expect("password reset");
      (link.url, token)
    })
  });

  let logs = String::from_utf8(writer.0.lock().expect("test log lock").clone()).expect("UTF-8 logs");
  assert!(
    logs.contains("password-reset tracing test collector active"),
    "the test-local tracing collector must be active"
  );
  assert!(
    logs.contains("password changed successfully"),
    "the capture must observe the exercised reset path"
  );
  for secret in [&link, &token, callback_sentinel, password_sentinel] {
    assert!(
      !logs.contains(secret),
      "password-reset tracing leaked a protected value"
    );
  }
}

/// API-RV-05c: External callback URLs must be rejected.
#[test]
fn magic_link_callback_rejects_external_urls() {
  assert!(validate_magic_link_callback("https://attacker.example/phish").is_err());
  assert!(validate_magic_link_callback("http://evil.com/token").is_err());
  assert!(validate_magic_link_callback("//evil.com/proto-relative").is_err());
  assert!(validate_magic_link_callback("javascript:alert(1)").is_err());
  assert!(validate_magic_link_callback("data:text/html,<script>").is_err());
}

/// API-RV-05c: Relative callback URLs must be accepted.
#[test]
fn magic_link_callback_accepts_relative_paths() {
  assert!(validate_magic_link_callback("/magic-link").is_ok());
  assert!(validate_magic_link_callback("/auth/callback?foo=bar").is_ok());
  assert!(validate_magic_link_callback("/").is_ok());
}
