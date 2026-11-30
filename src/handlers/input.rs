use crossterm::event::{Event as CEvent, EventStream, KeyEventKind};
use futures::StreamExt;
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

use crate::events::Event as AppEvent;

/// Translate a terminal event into an application event, dropping the kinds
/// the app does not use (key releases, focus changes).
fn map_event(evt: CEvent) -> Option<AppEvent> {
    match evt {
        CEvent::Key(k) if k.kind != KeyEventKind::Release => Some(AppEvent::Input(k)),
        CEvent::Paste(text) => Some(AppEvent::Paste(text)),
        CEvent::Mouse(m) => Some(AppEvent::Mouse(m)),
        CEvent::Resize(w, h) => Some(AppEvent::Resize(w, h)),
        _ => None,
    }
}

pub async fn run(tx: Sender<AppEvent>, cancel: CancellationToken) {
    let mut stream = EventStream::new();
    loop {
        tokio::select! {
            Some(Ok(evt)) = stream.next() => {
                if let Some(e) = map_event(evt) {
                    if tx.send(e).await.is_err() { break; }
                }
            }
            _ = cancel.cancelled() => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    #[test]
    fn key_press_maps_to_input() {
        let key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        assert!(matches!(
            map_event(CEvent::Key(key)),
            Some(AppEvent::Input(k)) if k.code == KeyCode::Char('a')
        ));
    }

    #[test]
    fn key_release_is_dropped() {
        let mut key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        key.kind = KeyEventKind::Release;
        assert!(map_event(CEvent::Key(key)).is_none());
    }

    #[test]
    fn paste_maps_to_paste_with_newlines_intact() {
        assert!(matches!(
            map_event(CEvent::Paste("AAPL\nTSLA".into())),
            Some(AppEvent::Paste(t)) if t == "AAPL\nTSLA"
        ));
    }

    #[test]
    fn mouse_maps_to_mouse() {
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        assert!(matches!(
            map_event(CEvent::Mouse(mouse)),
            Some(AppEvent::Mouse(_))
        ));
    }

    #[test]
    fn resize_maps_to_resize() {
        assert!(matches!(
            map_event(CEvent::Resize(80, 24)),
            Some(AppEvent::Resize(80, 24))
        ));
    }

    #[test]
    fn focus_events_are_dropped() {
        assert!(map_event(CEvent::FocusGained).is_none());
        assert!(map_event(CEvent::FocusLost).is_none());
    }
}
