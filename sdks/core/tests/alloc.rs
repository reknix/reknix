//! `track` and an idle `poll` run inside game frames: they must not allocate.
//! Alone in its file, so no other test counts here.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use reknix_core::{Client, Config, Value};

struct Counting;
static ON: AtomicBool = AtomicBool::new(false);
static COUNT: AtomicUsize = AtomicUsize::new(0);

fn count() {
    if ON.load(SeqCst) {
        COUNT.fetch_add(1, SeqCst);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout)
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        System.realloc(pointer, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn track_and_idle_poll_do_not_allocate() {
    let mut client = Client::new(Config {
        game_id: "g",
        send_every: 1e9,
        ..Config::default()
    });
    client.set_consent(true, 1e9);
    let long = "Ñ\"\u{1}".repeat(500);
    let params = [
        ("level", Value::Int(3)),
        ("time", Value::Float(1.25e-200)),
        ("name", Value::Str(&long)),
        ("won", Value::Bool(true)),
    ];
    let mut big = [("x", Value::Str(&long)); 12];
    big[0].0 = "first";

    ON.store(true, SeqCst);
    // Far past both queue limits, with and without a batch in flight.
    for i in 0..3000 {
        client.track("level_end", &params, 1e9 + f64::from(i));
        client.track("n", &[], 1e9);
        client.track("big", &big, 1e9);
    }
    ON.store(false, SeqCst);
    assert_eq!(COUNT.load(SeqCst), 0, "track allocated");

    // A full queue is due at once: send it, then idle.
    assert!(client.poll(2e9).is_some());
    ON.store(true, SeqCst);
    for i in 0..1000 {
        client.track("n", &params, 2e9 + f64::from(i));
        assert!(client.poll(2e9 + f64::from(i)).is_none());
    }
    ON.store(false, SeqCst);
    assert_eq!(COUNT.load(SeqCst), 0, "idle poll allocated");
}
