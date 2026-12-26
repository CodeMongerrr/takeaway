//! Deleting a note's recording.

use super::*;

const NOT_DELETED: &str = "Takeaway couldn't delete this recording. Please try again.";

impl Uploads {
    /// Deletes the recording from the audio player: stops playback, then deletes once the session's
    /// audio is idle.
    pub fn delete_recording(
        &mut self,
        runtime: &RuntimeHandle,
        session: SessionId,
        cx: &mut Context<Self>,
    ) {
        if self.deleting(&session) || self.running(&session) {
            return;
        }
        let host = match Host::new(runtime, &session, cx) {
            Ok(host) => host,
            Err(error) => return self.deleted(session, Err(error), cx),
        };
        if let Some(services) = cx.try_global::<MeetingServices>() {
            let playing = services.playback.snapshot().path;
            if playing.as_ref().and_then(|path| path.parent()) == Some(host.directory.as_path()) {
                let _ = services.playback.send(Command::Stop);
            }
        }
        self.deleting.insert(session.clone());
        cx.notify();
        let id = session.clone();
        let reply = runtime.service(move |_| async move {
            let _lease = host.activities.acquire(id.clone())?;
            let _audio_guard = host.activities.lock_session_audio(id.0.as_ref()).await;
            delete_audio(&host.runtime, host.directory, id).await
        });
        cx.spawn(async move |this, cx| {
            let result = match reply {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| this.deleted(session, result, cx));
        })
        .detach();
    }

    /// A failure leaves the recording on the note, so it must never pass silently.
    fn deleted(&mut self, session: SessionId, result: Result<()>, cx: &mut Context<Self>) {
        self.deleting.remove(&session);
        if let Err(error) = result {
            tracing::warn!(session_id = %session.0, %error, "recording not deleted");
            toasts::show(
                toasts::Toast::error(NOT_DELETED)
                    .id(format!("recording-delete-failed-{}", session.0)),
                cx,
            );
        }
        cx.emit(UploadEvent::AudioChanged(session));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_recording_that_could_not_be_deleted_says_so(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            toasts::install(cx);
        });
        let session = SessionId("kept".into());
        let uploads = cx.new(|_| Uploads::default());
        uploads.update(cx, |uploads, cx| {
            uploads.deleting.insert(session.clone());
            uploads.deleted(session.clone(), Err(failure("unlink refused")), cx);
            assert!(!uploads.deleting(&session));
        });
        cx.update(|cx| {
            let shown = toasts::active(cx);
            assert!(shown.iter().any(|(tone, message, _)| {
                *tone == toasts::Tone::Error && message.as_ref() == NOT_DELETED
            }));
        });
    }
}
