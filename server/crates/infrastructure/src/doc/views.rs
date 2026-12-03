// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocViewStore`] implementation for [`SqlxDocStore`].

use async_trait::async_trait;
use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::AuthResult;
use myoxus_application::doc::DocViewStore;

use super::SqlxDocStore;

#[async_trait]
impl DocViewStore for SqlxDocStore {
  async fn analytics_window(&self) -> AuthResult<Option<myoxus_application::doc::traits::DocViewAnalyticsWindow>> {
    // CURRENT_DATE and this connection's timezone also own the daily UPSERT.
    // End is inclusive for bucket reads; to is the exclusive end instant.
    let row = sqlx::query(
      "SELECT CURRENT_DATE - 28 AS start, CURRENT_DATE - 1 AS end, \
       (CURRENT_DATE - 28)::timestamp AT TIME ZONE current_setting('TimeZone') AS from_time, \
       CURRENT_DATE::timestamp AT TIME ZONE current_setting('TimeZone') AS to_time",
    )
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(Some(myoxus_application::doc::traits::DocViewAnalyticsWindow {
      start: row.get("start"),
      end: row.get("end"),
      from: row.get("from_time"),
      to: row.get("to_time"),
    }))
  }
  /// Zählt einen Seitenaufruf in der täglichen Aggregationstabelle.
  ///
  /// UPSERT auf `(workspace_id, doc_id, date)` — ein Eintrag pro Doc pro Tag.
  /// is_unique/is_guest werden als 0/1-Integer übergeben damit PostgreSQL sie
  /// direkt als Inkrement addieren kann (vermeidet CASE-Ausdrücke im SQL).
  #[instrument(skip(self))]
  async fn record_doc_view(&self, workspace_id: Uuid, doc_id: &str, is_unique: bool, is_guest: bool) -> AuthResult<()> {
    // Booleans → i64 für direktes Addieren im UPSERT-Inkrement.
    let unique_inc: i64 = if is_unique { 1 } else { 0 };
    let guest_inc: i64 = if is_guest { 1 } else { 0 };

    // UPSERT auf (workspace_id, doc_id, date): CURRENT_DATE partitioniert die
    // Aggregation täglich. total_views immer +1; unique_views/guest_views nur +1
    // wenn is_unique/is_guest gesetzt.
    sqlx::query(
      r#"
      INSERT INTO workspace_doc_view_daily
             (workspace_id, doc_id, date, total_views, unique_views, guest_views, last_accessed_at)
      VALUES ($1, $2, CURRENT_DATE, 1, $3, $4, now())
      ON CONFLICT (workspace_id, doc_id, date) DO UPDATE SET
        total_views    = workspace_doc_view_daily.total_views + 1,
        unique_views   = workspace_doc_view_daily.unique_views + $3,
        guest_views    = workspace_doc_view_daily.guest_views + $4,
        last_accessed_at = now(),
        updated_at     = now()
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(unique_inc)
    .bind(guest_inc)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Aktualisiert den letzten Zugriffszeitpunkt eines Workspace-Mitglieds.
  ///
  /// UPSERT auf `(workspace_id, user_id)` — ein Eintrag pro User pro Workspace.
  /// Bei Konflikt werden last_doc_id und last_accessed_at immer mit den neuen
  /// Werten überschrieben (letzter Zugriff gewinnt).
  #[instrument(skip(self))]
  async fn upsert_member_last_access(&self, workspace_id: Uuid, user_id: Uuid, doc_id: &str) -> AuthResult<()> {
    // UPSERT auf (workspace_id, user_id): speichert welches Doc der User zuletzt
    // aufgerufen hat. Wird für "zuletzt besucht"-Anzeigen im Frontend verwendet.
    sqlx::query(
      r#"
      INSERT INTO workspace_member_last_access
             (workspace_id, user_id, last_doc_id, last_accessed_at, updated_at)
      VALUES ($1, $2, $3, now(), now())
      ON CONFLICT (workspace_id, user_id) DO UPDATE SET
        last_doc_id      = $3,
        last_accessed_at = now(),
        updated_at       = now()
      "#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(doc_id)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip(self))]
  async fn list_member_last_access(
    &self,
    workspace_id: Uuid,
    doc_id: &str,
    query: Option<&str>,
    limit: i64,
    offset: i64,
  ) -> AuthResult<Vec<myoxus_application::doc::DocMemberLastAccess>> {
    let pattern = query
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .map(|value| format!("%{value}%"));
    let rows = sqlx::query(
      r#"SELECT mla.user_id, u.name, u.avatar_key, u.email,
                mla.last_accessed_at, mla.last_doc_id
         FROM workspace_member_last_access mla
         JOIN users u ON u.id = mla.user_id
         JOIN workspace_effective_roles wm
           ON wm.workspace_id = mla.workspace_id
          AND wm.user_id = mla.user_id
         JOIN workspaces w
           ON w.id = mla.workspace_id
          AND w.lifecycle_state = 'active'
          AND w.deleted_at IS NULL
         WHERE mla.workspace_id = $1
           AND mla.last_doc_id = $2
           AND ($3::text IS NULL OR u.name ILIKE $3 OR u.email ILIKE $3)
         ORDER BY mla.last_accessed_at DESC
         LIMIT $4 OFFSET $5"#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(pattern)
    .bind(limit)
    .bind(offset)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| myoxus_application::doc::DocMemberLastAccess {
          user_id: row.get("user_id"),
          name: row.get("name"),
          email: row.get("email"),
          avatar_key: row.get("avatar_key"),
          last_accessed_at: row.get("last_accessed_at"),
          last_doc_id: row.get("last_doc_id"),
        })
        .collect(),
    )
  }

  #[instrument(skip(self))]
  async fn count_member_last_access(&self, workspace_id: Uuid, doc_id: &str) -> AuthResult<i64> {
    sqlx::query_scalar(
      "SELECT COUNT(*)::bigint FROM workspace_member_last_access WHERE workspace_id = $1 AND last_doc_id = $2",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  #[instrument(skip(self))]
  async fn list_doc_view_daily(
    &self,
    workspace_id: Uuid,
    doc_id: &str,
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
  ) -> AuthResult<Vec<myoxus_application::doc::DocViewDaily>> {
    let rows = sqlx::query(
      r#"WITH days AS (
           SELECT generate_series($3::date, $4::date, interval '1 day')::date AS day
         )
         SELECT days.day AS date,
                COALESCE(v.total_views, 0) AS total_views,
                COALESCE(v.unique_views, 0) AS unique_views,
                COALESCE(v.guest_views, 0) AS guest_views
         FROM days
         LEFT JOIN workspace_doc_view_daily v
           ON v.workspace_id = $1 AND v.doc_id = $2 AND v.date = days.day
         ORDER BY date ASC"#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(start)
    .bind(end)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| myoxus_application::doc::DocViewDaily {
          date: row.get("date"),
          total_views: row.get("total_views"),
          unique_views: row.get("unique_views"),
          guest_views: row.get("guest_views"),
        })
        .collect(),
    )
  }
}
