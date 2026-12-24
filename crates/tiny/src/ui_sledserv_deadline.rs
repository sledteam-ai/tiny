//! Mutation feedback expires with the original connection or the response deadline.
use super::*;

impl UI {
    pub(crate) fn record_sledserv_request(
        &self,
        origin: MsgSource,
        command: &str,
        request_id: &str,
    ) -> bool {
        let noun = command.trim_start_matches('/').split_whitespace().next();
        if !matches!(noun, Some("hike" | "whoa")) {
            return self.sledserv_requests.record(origin, command, request_id);
        }
        let recorded = if noun == Some("whoa") {
            self.sledserv_requests.record(origin, command, request_id)
        } else {
            self.sledserv_requests
                .record_hike(origin, command, request_id, self.focus_revision())
        };
        if !recorded {
            return false;
        }
        let deadline = tokio::time::Instant::now() + hike::REQUEST_TIMEOUT;
        let ui = self.clone();
        let request_id = request_id.to_owned();
        tokio::task::spawn_local(async move {
            if ui.deadline(deadline).await
                && let Some(lost) = ui.sledserv_requests.expire_mutation(&request_id)
            {
                lost.report(&ui);
                ui.draw();
            }
        });
        true
    }
}
