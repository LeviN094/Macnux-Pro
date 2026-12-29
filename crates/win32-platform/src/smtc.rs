//! Windows 10/11 System Media Transport Controls (WinRT SMTC) bridge for Dynamic Island.
//! Reads live Now Playing metadata (Title, Artist, Playing state, 64×64 Album Art) and sends
//! Play/Pause/Next/Previous commands to Spotify, Chrome/Edge YouTube, VLC, and Media Player
//! on a dedicated background thread (0ms UI blocking!).

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;

use crate::icon::RgbaIcon;

#[derive(Debug, Clone, Default)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub album_art: Option<RgbaIcon>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
}

pub struct SmtcBridge {
    pub cmd_tx: Sender<MediaCommand>,
    pub state_rx: Receiver<MediaSnapshot>,
}

/// Spawns a lightweight background WinRT worker polling SMTC every 650ms (or immediately on
/// command) and emitting `MediaSnapshot` updates whenever track/playback state changes.
pub fn spawn_smtc_bridge() -> SmtcBridge {
    let (cmd_tx, cmd_rx) = mpsc::channel::<MediaCommand>();
    let (state_tx, state_rx) = mpsc::channel::<MediaSnapshot>();

    std::thread::Builder::new()
        .name("winrt-smtc-worker".into())
        .spawn(move || {
            let mut last_key = String::new();
            let mut last_art: Option<RgbaIcon> = None;

            loop {
                // Drain pending transport commands immediately
                let mut had_cmd = false;
                while let Ok(cmd) = cmd_rx.try_recv() {
                    let _ = send_media_command_sync(cmd);
                    had_cmd = true;
                }
                if had_cmd {
                    std::thread::sleep(Duration::from_millis(80));
                }

                let snap = query_media_snapshot_sync(&mut last_key, &mut last_art);
                let _ = state_tx.send(snap);

                // Wait up to 650ms or wake immediately on a new MediaCommand
                if let Ok(cmd) = cmd_rx.recv_timeout(Duration::from_millis(650)) {
                    let _ = send_media_command_sync(cmd);
                    std::thread::sleep(Duration::from_millis(80));
                    let snap = query_media_snapshot_sync(&mut last_key, &mut last_art);
                    let _ = state_tx.send(snap);
                }
            }
        })
        .ok();

    SmtcBridge { cmd_tx, state_rx }
}

fn send_media_command_sync(cmd: MediaCommand) -> windows::core::Result<()> {
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?;
    let session = mgr.GetCurrentSession()?;
    match cmd {
        MediaCommand::TogglePlayPause => {
            let _ = session.TryTogglePlayPauseAsync()?.get();
        }
        MediaCommand::Next => {
            let _ = session.TrySkipNextAsync()?.get();
        }
        MediaCommand::Previous => {
            let _ = session.TrySkipPreviousAsync()?.get();
        }
    }
    Ok(())
}

fn query_media_snapshot_sync(
    last_track_key: &mut String,
    cached_art: &mut Option<RgbaIcon>,
) -> MediaSnapshot {
    let Ok(mgr) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.get())
    else {
        return MediaSnapshot::default();
    };
    let Ok(session) = mgr.GetCurrentSession() else {
        last_track_key.clear();
        *cached_art = None;
        return MediaSnapshot::default();
    };

    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let Ok(props) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.get())
    else {
        return MediaSnapshot {
            has_session: true,
            is_playing,
            ..Default::default()
        };
    };

    let title = props
        .Title()
        .map(|s| s.to_string_lossy().trim().to_string())
        .unwrap_or_default();
    let artist = props
        .Artist()
        .map(|s| s.to_string_lossy().trim().to_string())
        .unwrap_or_default();

    if title.is_empty() && artist.is_empty() {
        return MediaSnapshot::default();
    }

    // Only decode album art bytes when the track changes (saves CPU/RAM!)
    let track_key = format!("{title}||{artist}");
    if track_key != *last_track_key {
        *last_track_key = track_key;
        *cached_art = props
            .Thumbnail()
            .ok()
            .and_then(|thumb_ref| decode_thumbnail_rgba(&thumb_ref, 96));
    }

    MediaSnapshot {
        has_session: true,
        is_playing,
        title,
        artist,
        album_art: cached_art.clone(),
    }
}

fn decode_thumbnail_rgba(
    thumb_ref: &windows::Storage::Streams::IRandomAccessStreamReference,
    size: u32,
) -> Option<RgbaIcon> {
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let byte_len = stream.Size().ok()?;
    if byte_len == 0 || byte_len > 8 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(byte_len as u32).ok()?.get().ok()?;
    let mut buf = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut buf).ok()?;

    let img = image::load_from_memory(&buf).ok()?;
    let resized = img
        .resize_to_fill(size, size, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some(RgbaIcon {
        width: resized.width(),
        height: resized.height(),
        rgba: resized.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_winrt_smtc_safely_without_panicking() {
        let mut key = String::new();
        let mut art = None;
        let snap = query_media_snapshot_sync(&mut key, &mut art);
        // Should cleanly return either active session or empty default
        if !snap.has_session {
            assert!(snap.title.is_empty());
        }
    }
}
