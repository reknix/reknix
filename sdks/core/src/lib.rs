//! The reknix analytics client without any I/O.
//!
//! No network, files, threads, clock or randomness: the game passes in the time
//! (seconds since 1970, UTC) and 16 random bytes, sends the request bodies from
//! [`Client::poll`] itself and stores the bytes from [`Client::save`].
//!
//! Nothing is recorded before [`Client::set_consent`]`(true, ..)`.

#![forbid(unsafe_code)]

mod blob;
mod json;
mod ring;

use std::collections::VecDeque;

use ring::Ring;

/// The server accepts at most 100 events in one request.
pub const BATCH: usize = 50;
/// Oldest events are dropped above this.
pub const MAX_QUEUE: usize = 1000;
/// Default for [`Config::max_bytes`].
pub const DEFAULT_MAX_BYTES: usize = 64 * 1024;
const RETRY_MIN: f64 = 5.0;
const RETRY_MAX: f64 = 600.0;
/// A shorter break, such as a full-screen ad, stays in the same session.
const SESSION_BREAK: f64 = 300.0;
/// The server allows 8192 bytes of params. The rest is a margin.
const MAX_PARAMS: usize = 8000;
const MAX_TEXT: usize = 1024;
/// Holds the largest event, plus one param that turns out not to fit.
const SCRATCH: usize = 16 * 1024;
/// New events are worth storing this many seconds after the last save.
const SAVE_EVERY: f64 = 5.0;
/// Where the events start in the end of a body, after the versions.
const EVENTS: &[u8] = b",\"events\":[";

/// What the client needs to know about the game.
#[derive(Debug, Clone, Copy)]
pub struct Config<'a> {
    pub game_id: &'a str,
    pub platform: &'a str,
    pub app_version: &'a str,
    pub os_version: &'a str,
    /// Seconds between batches, at least 1.
    pub send_every: f64,
    /// Bytes of memory for waiting events, from 1 KB to 512 KB.
    pub max_bytes: usize,
    /// Fresh random bytes on every launch. Player and session ids come from
    /// them, so the same seed twice gives the same ids.
    pub seed: [u8; 16],
}

impl<'a> Config<'a> {
    /// The settings without a default. The rest starts empty, with a batch
    /// every 30 seconds and [`DEFAULT_MAX_BYTES`] of memory:
    /// `Config { platform: "windows", ..Config::new("my-game", seed) }`.
    ///
    /// There is no `Default`, so that the seed cannot be forgotten: all
    /// players would get the same id.
    pub fn new(game_id: &'a str, seed: [u8; 16]) -> Self {
        Config {
            game_id,
            platform: "",
            app_version: "",
            os_version: "",
            send_every: 30.0,
            max_bytes: DEFAULT_MAX_BYTES,
            seed,
        }
    }
}

/// One value of an event param.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    Int(i64),
    /// NaN and infinity are sent as `null`.
    Float(f64),
    Bool(bool),
    /// Cut off after 1024 characters.
    Str(&'a str),
}

/// What [`Client::response`] did with the batch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// No batch was waiting for an answer, or its events were deleted.
    Ignored,
    /// The server took this many events.
    Sent(usize),
    /// The server refused this many events for good, so they were dropped.
    /// Check the settings.
    Refused(usize),
    /// The batch is kept and sent again after this many seconds.
    Retry(f64),
}

/// The analytics client. Not thread safe: use it from one thread.
pub struct Client {
    /// The start of a body, up to the player id.
    head: Vec<u8>,
    /// From after the player id to the first event.
    tail: Vec<u8>,
    has_game: bool,
    interval: f64,
    cap: usize,

    /// Waiting events as JSON, oldest first, and the length of each.
    ring: Ring,
    lens: VecDeque<u32>,
    /// The event being built.
    scratch: Vec<u8>,
    building: bool,
    /// Where the params object starts in `scratch`, or 0.
    params_at: usize,

    /// The batch being sent. It is kept as it is until the server answers for
    /// good. Ends with a NUL byte for C callers.
    body: Vec<u8>,
    /// Where each event of the batch is in `body`.
    held: Vec<(u32, u32)>,
    in_flight: bool,
    /// The batch being sent was deleted, but its request may still read `body`.
    stale: bool,
    saved: Vec<u8>,
    /// Something changed that must be stored now.
    dirty: bool,
    /// Events were added since the last save, and when that save was.
    grown: bool,
    saved_at: f64,
    /// Versions of an earlier run, added to the events of that run while they
    /// are restored. Empty at any other time.
    stamp: Vec<u8>,

    consent: bool,
    player: Option<[u8; 16]>,
    session: Option<[u8; 16]>,
    session_start: f64,
    /// The number of the last event in this session. The server skips numbers
    /// it has, so an event that is sent twice counts once.
    seq: u32,
    paused_at: Option<f64>,

    /// The latest time the game passed in.
    now: f64,
    /// When to send next, and when that was decided.
    due: f64,
    armed: f64,
    retry: f64,
    rng: [u64; 2],
}

impl Client {
    pub fn new(config: Config) -> Self {
        let mut head = b"{\"game_id\":".to_vec();
        json::string(&mut head, config.game_id, 64);
        head.extend_from_slice(b",\"player_id\":\"");
        let mut tail = b"\",\"platform\":".to_vec();
        json::string(&mut tail, config.platform, 32);
        tail.extend_from_slice(b",\"app_version\":");
        json::string(&mut tail, config.app_version, 32);
        tail.extend_from_slice(b",\"os_version\":");
        json::string(&mut tail, config.os_version, 64);
        tail.extend_from_slice(EVENTS);

        let interval = if config.send_every.is_finite() {
            config.send_every.max(1.0)
        } else {
            30.0
        };
        let cap = config.max_bytes.clamp(1024, 512 * 1024);
        let half = |at: usize| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&config.seed[at..at + 8]);
            u64::from_le_bytes(bytes)
        };
        Client {
            head,
            tail,
            has_game: config.game_id.chars().any(|c| c != '\0'),
            interval,
            cap,
            ring: Ring::new(cap),
            lens: VecDeque::with_capacity(MAX_QUEUE),
            scratch: Vec::with_capacity(SCRATCH),
            building: false,
            params_at: 0,
            body: Vec::new(),
            held: Vec::with_capacity(BATCH),
            in_flight: false,
            stale: false,
            saved: Vec::new(),
            dirty: false,
            grown: false,
            saved_at: 0.0,
            stamp: Vec::new(),
            consent: false,
            player: None,
            session: None,
            session_start: 0.0,
            seq: 0,
            paused_at: None,
            now: 0.0,
            due: f64::INFINITY,
            armed: 0.0,
            retry: 0.0,
            // Never all zero, which the generator cannot leave.
            rng: [half(0) ^ 0x9e37_79b9_7f4a_7c15, half(8)],
        }
    }

    /// Restores what [`save`](Self::save) gave in an earlier run. Call it once,
    /// right after [`new`](Self::new); pass an empty slice on the first launch.
    /// Bytes that are damaged or not ours are ignored.
    pub fn load(&mut self, blob: &[u8], now: f64) {
        self.set_now(now);
        self.forget();
        self.consent = false;
        self.paused_at = None;
        self.dirty = false;
        let Some(state) = blob::read(blob) else {
            return;
        };
        self.consent = state.consent;
        if !self.consent {
            return;
        }
        self.player = state.player;
        // The game or the system may have been updated since these events.
        if state.versions != self.versions() {
            self.stamp.extend_from_slice(state.versions);
        }
        for event in state.events() {
            self.scratch.clear();
            if event.len() <= SCRATCH {
                self.scratch.extend_from_slice(event);
                // An event without versions of its own ends with the timestamp.
                let at = event.len().checked_sub(35);
                if at.is_some_and(|at| event[at..].starts_with(b"\"timestamp\":\"")) {
                    self.scratch.pop();
                    self.scratch.extend_from_slice(&self.stamp);
                    self.scratch.push(b'}');
                }
                self.push();
            }
        }
        // The last run was closed by the system: end its session now.
        if let Some((id, start, end)) = state.session {
            self.session = Some(id);
            self.session_start = clean_time(start, 0.0);
            // The last events may have been sent and never stored. A number they
            // had would be skipped, and a gap does no harm.
            self.seq = state.seq.saturating_add(MAX_QUEUE as u32);
            self.end_session(clean_time(end, self.session_start));
        }
        self.stamp.clear();
        self.begin_session();
    }

    /// Stores the player's choice. Refusing deletes the player id and every
    /// event that was not sent yet.
    pub fn set_consent(&mut self, agreed: bool, now: f64) {
        self.set_now(now);
        if agreed == self.consent {
            return;
        }
        self.consent = agreed;
        if agreed {
            self.begin_session();
        } else {
            self.forget();
        }
        self.dirty = true;
    }

    pub fn has_consent(&self) -> bool {
        self.consent
    }

    /// Records one event. The name and the keys are cut to 64 characters. An
    /// empty name, `.` and `..` are ignored. After [`close`](Self::close), a
    /// new session starts first.
    pub fn track(&mut self, event_type: &str, params: &[(&str, Value)], now: f64) {
        self.set_now(now);
        self.begin(event_type);
        for &(key, value) in params {
            self.param(key, value);
        }
        self.end(now);
    }

    /// Starts an event, for callers that cannot build a slice of params. Follow
    /// with [`param`](Self::param) and [`end`](Self::end).
    pub fn begin(&mut self, event_type: &str) {
        self.scratch.clear();
        self.params_at = 0;
        self.building = false;
        if !self.consent {
            return;
        }
        self.scratch.extend_from_slice(b"{\"event_type\":");
        let at = self.scratch.len();
        json::string(&mut self.scratch, event_type, 64);
        // The server refuses these, and one bad event fails its whole batch.
        self.building = !matches!(&self.scratch[at..], b"\"\"" | b"\".\"" | b"\"..\"");
        // The game closed, then went on: a quit the player cancelled. Start the
        // session here, because it uses the same buffer as this event.
        if self.building && self.session.is_none() && &self.scratch[at..] != b"\"session_end\"" {
            self.begin_session();
            // There is a session now, so this does not come back here.
            self.begin(event_type);
        }
    }

    /// Adds a param to the event started by [`begin`](Self::begin). A param that
    /// would take the params over the server's size limit is left out.
    pub fn param(&mut self, key: &str, value: Value) {
        if !self.building {
            return;
        }
        let mark = self.scratch.len();
        let start = if self.params_at == 0 {
            self.scratch.extend_from_slice(b",\"params\":{");
            self.scratch.len() - 1
        } else {
            self.scratch.push(b',');
            self.params_at
        };
        json::string(&mut self.scratch, key, 64);
        self.scratch.push(b':');
        json::value(&mut self.scratch, value, MAX_TEXT);
        if self.scratch.len() - start + 1 > MAX_PARAMS {
            self.scratch.truncate(mark);
        } else {
            self.params_at = start;
        }
    }

    /// Records the event started by [`begin`](Self::begin).
    pub fn end(&mut self, now: f64) {
        self.set_now(now);
        if std::mem::take(&mut self.building) {
            self.finish(self.now);
        }
    }

    /// Makes the next [`poll`](Self::poll) send now, without waiting for the
    /// interval.
    pub fn flush(&mut self, now: f64) {
        self.set_now(now);
        if self.consent && !self.in_flight {
            self.send_in(0.0);
        }
    }

    /// Call every frame. Returns the JSON to `POST` to `/api/v1/events` when a
    /// batch is due, and nothing until [`response`](Self::response) was called
    /// for it. Costs a couple of comparisons when nothing is due.
    pub fn poll(&mut self, now: f64) -> Option<&[u8]> {
        self.set_now(now);
        if self.now < self.due && self.now >= self.armed {
            return None;
        }
        if self.in_flight {
            return None;
        }
        self.due = f64::INFINITY;
        self.armed = self.now;
        if !self.has_game {
            return None;
        }
        if self.held.is_empty() && !self.build_batch() {
            return None;
        }
        self.in_flight = true;
        Some(&self.body[..self.body.len() - 1])
    }

    /// The batch [`poll`](Self::poll) just returned, with a NUL byte after it.
    /// Empty when no batch is in flight.
    pub fn body_with_nul(&self) -> &[u8] {
        if self.in_flight {
            &self.body
        } else {
            &[]
        }
    }

    /// The HTTP status of the batch from [`poll`](Self::poll), or 0 when there
    /// was no connection, the request timed out or you cancelled it. Call it for
    /// every batch, also when the player refused consent in the meantime.
    pub fn response(&mut self, status: u16, now: f64) -> Outcome {
        self.set_now(now);
        if !self.in_flight {
            return Outcome::Ignored;
        }
        self.in_flight = false;
        if std::mem::take(&mut self.stale) {
            // The answer is about deleted events. New ones may be waiting.
            self.body.clear();
            if !self.lens.is_empty() {
                self.send_in(self.interval);
            }
            return Outcome::Ignored;
        }
        self.dirty = true;
        let count = self.held.len();
        let outcome = match status {
            200 => {
                self.retry = 0.0;
                Outcome::Sent(count)
            }
            // These events can never be accepted. Sending them again would
            // block every later event.
            400 | 413 | 422 => Outcome::Refused(count),
            _ => {
                self.retry = (self.retry * 2.0).clamp(RETRY_MIN, RETRY_MAX);
                // A random part, so that players do not all come back at the
                // same second after an outage.
                let random = (self.random() >> 11) as f64 / (1u64 << 53) as f64;
                let wait = self.retry * (0.75 + 0.5 * random);
                self.send_in(wait);
                return Outcome::Retry(wait);
            }
        };
        self.held.clear();
        self.body.clear();
        if self.lens.len() >= BATCH {
            self.send_in(0.0);
        } else if !self.lens.is_empty() {
            self.send_in(self.interval);
        } else {
            self.due = f64::INFINITY;
        }
        outcome
    }

    /// The app went to the background. Save right after this, and poll: the
    /// system may close the app without another word.
    pub fn pause(&mut self, now: f64) {
        self.set_now(now);
        self.paused_at = Some(self.now);
        if self.consent {
            self.dirty = true;
            self.flush(now);
        }
    }

    /// The app is back. After more than 300 seconds a new session starts.
    pub fn resume(&mut self, now: f64) {
        self.set_now(now);
        let Some(paused) = self.paused_at.take() else {
            return;
        };
        if self.consent && self.now - paused > SESSION_BREAK {
            self.end_session(paused);
            self.begin_session();
        }
    }

    /// The game is closing: ends the session. Save after this. An event recorded
    /// later, such as after a cancelled quit, starts a new session.
    pub fn close(&mut self, now: f64) {
        self.set_now(now);
        self.paused_at = None;
        if self.consent {
            self.end_session(self.now);
            self.dirty = true;
            self.flush(now);
        }
    }

    /// The bytes to store, or nothing. Call it every frame, store what it
    /// returns and pass that to [`load`](Self::load) on the next launch.
    ///
    /// It returns bytes at once after consent, pause, close and an answer from
    /// the server, and at most every 5 seconds when only new events wait. The
    /// time is the `now` of the last call that had one.
    pub fn save(&mut self) -> Option<&[u8]> {
        // A clock that was set back does not count as recent.
        let recent = (0.0..SAVE_EVERY).contains(&(self.now - self.saved_at));
        if !(self.dirty || self.grown && !recent) {
            return None;
        }
        self.dirty = false;
        self.grown = false;
        self.saved_at = self.now;
        let end = self.paused_at.unwrap_or(self.now);
        let session = self.session.map(|id| (id, self.session_start, end));
        // Not through `versions`, which would borrow all of `self`.
        let versions = &self.tail[1..self.tail.len() - EVENTS.len()];
        let mut out = blob::Writer::new(
            &mut self.saved,
            self.consent,
            self.player,
            session,
            self.seq,
            versions,
        );
        for &(at, len) in &self.held {
            out.event(&self.body[at as usize..(at + len) as usize], &[]);
        }
        let mut from = 0;
        for &len in &self.lens {
            let (first, rest) = self.ring.get(from, len as usize);
            out.event(first, rest);
            from += len as usize;
        }
        out.finish();
        Some(&self.saved)
    }

    /// Events not yet accepted by the server.
    pub fn pending(&self) -> usize {
        self.held.len() + self.lens.len()
    }

    /// `,"platform":..,"app_version":..,"os_version":..`, as in a body.
    fn versions(&self) -> &[u8] {
        &self.tail[1..self.tail.len() - EVENTS.len()]
    }

    fn set_now(&mut self, now: f64) {
        self.now = clean_time(now, self.now);
    }

    fn send_in(&mut self, seconds: f64) {
        self.armed = self.now;
        self.due = self.now + seconds;
    }

    fn forget(&mut self) {
        self.ring.clear();
        self.lens.clear();
        self.held.clear();
        // A request that is still running keeps its bytes until its answer.
        self.stale = self.in_flight;
        if !self.in_flight {
            self.body.clear();
        }
        self.scratch.clear();
        self.building = false;
        self.player = None;
        self.session = None;
        self.due = f64::INFINITY;
        self.retry = 0.0;
    }

    fn begin_session(&mut self) {
        if self.player.is_none() {
            self.player = Some(self.random_id());
        }
        self.session = Some(self.random_id());
        self.session_start = self.now;
        self.seq = 0;
        self.dirty = true;
        self.track("session_start", &[], self.now);
    }

    fn end_session(&mut self, at: f64) {
        if self.session.is_none() {
            return;
        }
        let seconds = (at - self.session_start).max(0.0) as i64;
        self.begin("session_end");
        self.param("seconds", Value::Int(seconds));
        if std::mem::take(&mut self.building) {
            self.finish(at);
        }
        self.session = None;
    }

    /// Closes the event in `scratch` and queues it.
    fn finish(&mut self, at: f64) {
        if self.params_at != 0 {
            self.scratch.push(b'}');
        }
        if self.session.is_some() {
            self.seq = self.seq.saturating_add(1);
            self.scratch.extend_from_slice(b",\"seq\":");
            json::value(&mut self.scratch, Value::Int(self.seq.into()), 0);
        }
        self.scratch.extend_from_slice(b",\"session_id\":\"");
        if let Some(id) = self.session {
            json::hex(&mut self.scratch, &id);
        }
        self.scratch.extend_from_slice(b"\",\"timestamp\":\"");
        json::utc(&mut self.scratch, at);
        self.scratch.push(b'"');
        self.scratch.extend_from_slice(&self.stamp);
        self.scratch.push(b'}');
        self.push();
    }

    /// Moves the event in `scratch` to the end of the queue.
    fn push(&mut self) {
        let len = self.scratch.len();
        if len > self.cap {
            return;
        }
        // The batch being sent is not in the ring, so it stays.
        while self.pending() >= MAX_QUEUE || self.ring.len() + len > self.cap {
            let Some(oldest) = self.lens.pop_front() else {
                return;
            };
            self.ring.drop_front(oldest as usize);
        }
        self.ring.push(&self.scratch);
        self.lens.push_back(len as u32);
        self.grown = true;
        if !self.in_flight {
            if self.pending() >= BATCH && self.retry == 0.0 {
                self.send_in(0.0);
            } else if self.due == f64::INFINITY {
                self.send_in(self.interval);
            }
        }
    }

    /// Moves the oldest events out of the queue into `body`.
    fn build_batch(&mut self) -> bool {
        let count = self.lens.len().min(BATCH);
        let Some(player) = self.player else {
            return false;
        };
        if count == 0 {
            return false;
        }
        let bytes: usize = self.lens.iter().take(count).map(|&len| len as usize).sum();
        self.body.clear();
        self.body
            .reserve(self.head.len() + 32 + self.tail.len() + bytes + count + 3);
        self.body.extend_from_slice(&self.head);
        json::hex(&mut self.body, &player);
        self.body.extend_from_slice(&self.tail);
        let mut from = 0;
        for (i, &len) in self.lens.iter().take(count).enumerate() {
            if i > 0 {
                self.body.push(b',');
            }
            self.held.push((self.body.len() as u32, len));
            let (first, rest) = self.ring.get(from, len as usize);
            self.body.extend_from_slice(first);
            self.body.extend_from_slice(rest);
            from += len as usize;
        }
        self.body.extend_from_slice(b"]}\0");
        self.ring.drop_front(bytes);
        self.lens.drain(..count);
        true
    }

    /// xoroshiro128++
    fn random(&mut self) -> u64 {
        let [s0, mut s1] = self.rng;
        let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
        s1 ^= s0;
        self.rng = [s0.rotate_left(49) ^ s1 ^ (s1 << 21), s1.rotate_left(28)];
        result
    }

    fn random_id(&mut self) -> [u8; 16] {
        let mut id = [0; 16];
        id[..8].copy_from_slice(&self.random().to_le_bytes());
        id[8..].copy_from_slice(&self.random().to_le_bytes());
        id
    }
}

/// Keeps the time inside what a timestamp can hold.
fn clean_time(now: f64, last: f64) -> f64 {
    if now.is_finite() {
        // The last second of the year 9999.
        now.clamp(0.0, 253_402_300_799.0)
    } else {
        last
    }
}
