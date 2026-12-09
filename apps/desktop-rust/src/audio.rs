// Playback: the resolved m4a bytes are decoded by rodio (symphonia) straight
// from memory, so seeking is sample-accurate and no temp file is needed.

use std::io::Cursor;
use std::time::Duration;

use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};

pub struct Player {
    // Holding the output stream keeps the device open; dropping it stops audio.
    #[allow(dead_code)]
    stream: Option<OutputStream>,
    sink: Option<Sink>,
    pub duration: f64,
    volume: f32,
}

impl Player {
    pub fn new() -> Self {
        match OutputStreamBuilder::open_default_stream() {
            Ok(stream) => {
                let sink = Sink::connect_new(stream.mixer());
                sink.set_volume(0.9);
                Self { stream: Some(stream), sink: Some(sink), duration: 0.0, volume: 0.9 }
            }
            Err(_) => Self { stream: None, sink: None, duration: 0.0, volume: 0.9 },
        }
    }

    pub fn available(&self) -> bool {
        self.sink.is_some()
    }

    /// Decodes and starts playing `bytes`. Returns the track duration in
    /// seconds (0 when the container does not advertise it).
    ///
    /// Every track gets a fresh sink: appending to a stopped sink blocks until
    /// the previous sound drains, which would freeze the UI thread for minutes.
    pub fn load(&mut self, bytes: Vec<u8>) -> Result<f64, String> {
        let stream = self.stream.as_ref().ok_or_else(|| "No audio output device available.".to_string())?;
        if let Some(old) = self.sink.take() {
            old.stop();
        }
        let decoder = Decoder::new(Cursor::new(bytes)).map_err(|e| format!("Couldn't decode this track ({e})."))?;
        let duration = decoder.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let sink = Sink::connect_new(stream.mixer());
        sink.set_volume(self.volume);
        sink.append(decoder);
        sink.play();
        self.sink = Some(sink);
        self.duration = duration;
        Ok(duration)
    }

    pub fn stop(&mut self) {
        if let Some(sink) = &self.sink {
            sink.stop();
        }
        self.duration = 0.0;
    }

    pub fn play(&self) {
        if let Some(sink) = &self.sink {
            sink.play();
        }
    }

    pub fn pause(&self) {
        if let Some(sink) = &self.sink {
            sink.pause();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().map(|s| s.is_paused()).unwrap_or(true)
    }

    pub fn position(&self) -> f64 {
        self.sink
            .as_ref()
            .map(|s| s.get_pos().as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn seek(&self, secs: f64) -> bool {
        let Some(sink) = &self.sink else { return false };
        let target = Duration::from_secs_f64(secs.max(0.0));
        sink.try_seek(target).is_ok()
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(sink) = &self.sink {
            sink.set_volume(self.volume);
        }
    }

    pub fn finished(&self) -> bool {
        self.sink.as_ref().map(|s| s.empty()).unwrap_or(false)
    }
}
