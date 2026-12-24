/// Per-socket subscription setup — notification and Copilot fanout loops.
///
/// Called once per connection from `on_connect`. Spawns two long-running
/// `tokio::spawn` loops that forward broadcast messages to the socket:
/// - `run_notification_fanout_loop` — forwards `notification:push` events
/// - `run_copilot_fanout_loop` — forwards `copilot:event` envelopes
use std::sync::Arc;

use serde_json::json;
use socketioxide::extract::SocketRef;
use tokio::sync::broadcast;
use tracing::{debug, info, warn};
use uuid::Uuid;

use myoxus_application::doc::DocLoadCancellation;

use crate::state::ApiState;

use super::super::fanout::{copilot_ui_fanout_tx, database_fanout_tx, notification_fanout_tx};
use super::super::state::{
  SOCKET_USER_MAP, is_copilot_subscribed, is_notification_subscribed, record_notification_delivery, socket_cancellation,
};
use super::super::types::{
  CopilotUiEventEnvelope, CopilotUiFanoutMessage, DatabaseChangeFanoutMessage, NotificationFanoutMessage,
  NotificationPushEnvelope,
};

/// Spawn per-socket notification, Copilot, and Database fanout loops.
///
/// Each task exits immediately when the socket's [`DocLoadCancellation`] fires
/// on disconnect, session revocation, or shutdown so closed sockets never leak
/// tasks or retain strong [`SocketRef`] handles.
pub(in crate::websocket) fn spawn_socket_subscriptions(socket: SocketRef, _state: Arc<ApiState>) {
  let auth_socket = socket.clone();
  tokio::spawn(async move {
    let socket_id = auth_socket.id.to_string();
    let user_id = match SOCKET_USER_MAP.get(&socket_id).map(|v| *v) {
      Some(id) => id,
      None => {
        // Should never happen — middleware guarantees auth before on_connect
        warn!(sid = %auth_socket.id, "on_connect: user not in SOCKET_USER_MAP (middleware bug?)");
        let _ = auth_socket.disconnect();
        return;
      }
    };
    let Some(cancellation) = socket_cancellation(&socket_id) else {
      debug!(sid = %auth_socket.id, "socket already disconnected before fanout subscriptions started");
      return;
    };
    SOCKET_USER_MAP.insert(socket_id.clone(), user_id);
    info!(user_id = %user_id, sid = %auth_socket.id, "websocket: client connected");

    // Start notification fanout loop
    let fanout_rx = notification_fanout_tx().subscribe();
    tokio::spawn(run_notification_fanout_loop(
      auth_socket.clone(),
      socket_id.clone(),
      user_id,
      fanout_rx,
      cancellation.clone(),
    ));

    // Start copilot fanout loop
    let copilot_rx = copilot_ui_fanout_tx().subscribe();
    tokio::spawn(run_copilot_fanout_loop(
      auth_socket.clone(),
      socket_id.clone(),
      user_id,
      copilot_rx,
      cancellation.clone(),
    ));

    if let Some(tx) = database_fanout_tx() {
      tokio::spawn(run_database_fanout_loop(
        auth_socket,
        socket_id,
        tx.subscribe(),
        cancellation,
      ));
    }
  });
}

async fn recv_or_cancelled<T: Clone>(
  rx: &mut broadcast::Receiver<T>,
  cancellation: &DocLoadCancellation,
) -> Option<Result<T, broadcast::error::RecvError>> {
  tokio::select! {
    biased;
    _ = cancellation.cancelled() => None,
    recv = rx.recv() => Some(recv),
  }
}

async fn run_database_fanout_loop(
  socket: SocketRef,
  socket_id: String,
  mut rx: broadcast::Receiver<DatabaseChangeFanoutMessage>,
  cancellation: DocLoadCancellation,
) {
  while let Some(recv) = recv_or_cancelled(&mut rx, &cancellation).await {
    match recv {
      Ok(message) => {
        let joined = if message.workspace_hint {
          super::super::state::has_space_membership(
            &socket_id,
            &super::super::state::make_space_key(
              super::super::types::SpaceType::Workspace,
              &message.workspace_id.to_string(),
            ),
          )
        } else {
          super::super::state::DATABASE_PRESENCE
            .get(&socket_id)
            .is_some_and(|memberships| memberships.contains_key(&(message.workspace_id, message.database_id)))
        };
        if !joined {
          continue;
        }
        let event = if message.workspace_hint {
          "database:tasks-changed"
        } else {
          "database:change"
        };
        if let Err(error) = socket.emit(event, &message.payload) {
          debug!(sid = %socket_id, error = %error, "socket closed while pushing database change");
          break;
        }
      }
      Err(broadcast::error::RecvError::Closed) => break,
      Err(broadcast::error::RecvError::Lagged(skipped)) => {
        warn!(sid = %socket_id, skipped, "database change fanout lag detected");
      }
    }
  }
}

async fn run_notification_fanout_loop(
  socket: SocketRef,
  socket_id: String,
  user_id: Uuid,
  mut rx: broadcast::Receiver<NotificationFanoutMessage>,
  cancellation: DocLoadCancellation,
) {
  while let Some(recv) = recv_or_cancelled(&mut rx, &cancellation).await {
    match recv {
      Ok(message) => {
        if message.user_id != user_id {
          continue;
        }
        if !is_notification_subscribed(&socket_id) {
          continue;
        }
        let envelope = NotificationPushEnvelope {
          event_id: message.event_id.clone(),
          event_type: message.event_type,
          payload: message.payload,
        };
        record_notification_delivery(&socket_id, &message.event_id);
        if let Err(error) = socket.emit("notification:push", &envelope) {
          debug!(sid = %socket_id, %user_id, error = %error, "socket closed while pushing notification");
          break;
        }
      }
      Err(broadcast::error::RecvError::Closed) => break,
      Err(broadcast::error::RecvError::Lagged(skipped)) => {
        warn!(sid = %socket_id, %user_id, skipped, "notification fanout lag detected for socket");
      }
    }
  }
}

async fn run_copilot_fanout_loop(
  socket: SocketRef,
  socket_id: String,
  user_id: Uuid,
  mut rx: broadcast::Receiver<CopilotUiFanoutMessage>,
  cancellation: DocLoadCancellation,
) {
  while let Some(recv) = recv_or_cancelled(&mut rx, &cancellation).await {
    match recv {
      Ok(message) => {
        if message.user_id != user_id {
          continue;
        }
        if !is_copilot_subscribed(&socket_id) {
          continue;
        }
        let envelope = CopilotUiEventEnvelope {
          event_id: message.event_id,
          event_type: message.event_type,
          session_id: message.session_id,
          payload: message.payload,
        };
        if let Err(error) = socket.emit("copilot:event", &json!({ "data": envelope })) {
          debug!(sid = %socket_id, error = %error, "socket closed while pushing copilot event");
          break;
        }
      }
      Err(broadcast::error::RecvError::Closed) => break,
      Err(broadcast::error::RecvError::Lagged(skipped)) => {
        warn!(sid = %socket_id, %user_id, skipped, "copilot event fanout lag detected");
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use myoxus_application::doc::DocLoadCancellationReason;

  use super::*;
  use crate::websocket::state::{cancel_socket_doc_loads, register_socket_doc_load_state};

  #[tokio::test]
  async fn fanout_wait_exits_immediately_on_socket_disconnect() {
    let socket_id = format!("fanout-cancel-{}", Uuid::new_v4());
    register_socket_doc_load_state(&socket_id);
    let cancellation = socket_cancellation(&socket_id).expect("registered socket cancellation");
    let (_tx, mut rx) = broadcast::channel::<u8>(8);

    let waiter = tokio::spawn(async move { recv_or_cancelled(&mut rx, &cancellation).await });
    tokio::task::yield_now().await;

    cancel_socket_doc_loads(&socket_id, DocLoadCancellationReason::Disconnect);
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
      .await
      .expect("fanout wait must exit immediately on disconnect")
      .expect("fanout task join");
    assert!(result.is_none());
    assert!(socket_cancellation(&socket_id).is_none());
  }
}
