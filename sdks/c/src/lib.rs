//! The C ABI of `reknix-core`. `reknix.h` documents every function.
//!
//! Safety, for all of them: a client pointer is null or comes from
//! [`reknix_new`] and was not freed, and no two threads use it at once. A string
//! is null or ends with NUL. Other pointers are null or point to as many bytes
//! as the header says. Panics never cross into C.

#![allow(clippy::missing_safety_doc)]

use std::borrow::Cow;
use std::ffi::{c_char, c_int, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use reknix_core::{Client, Config, Outcome, Value, DEFAULT_MAX_BYTES};

#[allow(non_camel_case_types)]
pub struct reknix_client(Client);

unsafe fn text<'a>(pointer: *const c_char) -> Cow<'a, str> {
    if pointer.is_null() {
        Cow::Borrowed("")
    } else {
        CStr::from_ptr(pointer).to_string_lossy()
    }
}

/// Runs `call` on the client, or gives `otherwise` for null or a panic.
unsafe fn with<T>(
    client: *mut reknix_client,
    otherwise: T,
    call: impl FnOnce(&mut Client) -> T,
) -> T {
    let Some(client) = client.as_mut() else {
        return otherwise;
    };
    catch_unwind(AssertUnwindSafe(|| call(&mut client.0))).unwrap_or(otherwise)
}

/// Returns a pointer to the bytes and writes their count, or returns null.
unsafe fn bytes(found: Option<(*const u8, usize)>, len: *mut usize) -> *const u8 {
    let (pointer, count) = found.unwrap_or((ptr::null(), 0));
    if !len.is_null() {
        *len = count;
    }
    pointer
}

#[no_mangle]
pub unsafe extern "C" fn reknix_new(
    game_id: *const c_char,
    platform: *const c_char,
    app_version: *const c_char,
    os_version: *const c_char,
    send_every: f64,
    max_bytes: u32,
    seed: *const u8,
) -> *mut reknix_client {
    catch_unwind(|| {
        let mut random = [0; 16];
        if !seed.is_null() {
            ptr::copy_nonoverlapping(seed, random.as_mut_ptr(), random.len());
        }
        // Without random bytes, every player would get the same id.
        if random == [0; 16] {
            return ptr::null_mut();
        }
        let game_id = text(game_id);
        let client = Client::new(Config {
            platform: &text(platform),
            app_version: &text(app_version),
            os_version: &text(os_version),
            send_every: if send_every > 0.0 { send_every } else { 30.0 },
            max_bytes: match max_bytes {
                0 => DEFAULT_MAX_BYTES,
                bytes => bytes as usize,
            },
            ..Config::new(&game_id, random)
        });
        Box::into_raw(Box::new(reknix_client(client)))
    })
    .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn reknix_free(client: *mut reknix_client) {
    if !client.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(client))));
    }
}

#[no_mangle]
pub unsafe extern "C" fn reknix_load(
    client: *mut reknix_client,
    blob: *const u8,
    len: usize,
    now: f64,
) {
    let blob = if blob.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(blob, len)
    };
    with(client, (), |c| c.load(blob, now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_set_consent(client: *mut reknix_client, agreed: c_int, now: f64) {
    with(client, (), |c| c.set_consent(agreed != 0, now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_has_consent(client: *mut reknix_client) -> c_int {
    with(client, 0, |c| c.has_consent().into())
}

#[no_mangle]
pub unsafe extern "C" fn reknix_track(
    client: *mut reknix_client,
    event_type: *const c_char,
    now: f64,
) {
    with(client, (), |c| c.track(&text(event_type), &[], now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_begin(client: *mut reknix_client, event_type: *const c_char) {
    with(client, (), |c| c.begin(&text(event_type)));
}

unsafe fn param(client: *mut reknix_client, key: *const c_char, value: Value) {
    with(client, (), |c| c.param(&text(key), value));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_param_int(
    client: *mut reknix_client,
    key: *const c_char,
    value: i64,
) {
    param(client, key, Value::Int(value));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_param_float(
    client: *mut reknix_client,
    key: *const c_char,
    value: f64,
) {
    param(client, key, Value::Float(value));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_param_bool(
    client: *mut reknix_client,
    key: *const c_char,
    value: c_int,
) {
    param(client, key, Value::Bool(value != 0));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_param_str(
    client: *mut reknix_client,
    key: *const c_char,
    value: *const c_char,
) {
    param(client, key, Value::Str(&text(value)));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_end(client: *mut reknix_client, now: f64) {
    with(client, (), |c| c.end(now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_flush(client: *mut reknix_client, now: f64) {
    with(client, (), |c| c.flush(now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_poll(
    client: *mut reknix_client,
    now: f64,
    len: *mut usize,
) -> *const c_char {
    let body = with(client, None, |c| {
        c.poll(now)?;
        let body = c.body_with_nul();
        Some((body.as_ptr(), body.len() - 1))
    });
    bytes(body, len).cast()
}

#[no_mangle]
pub unsafe extern "C" fn reknix_response(
    client: *mut reknix_client,
    status: c_int,
    now: f64,
) -> c_int {
    let status = u16::try_from(status).unwrap_or(0);
    with(client, 0, |c| match c.response(status, now) {
        Outcome::Ignored => 0,
        Outcome::Sent(_) => 1,
        Outcome::Refused(_) => 2,
        Outcome::Retry(_) => 3,
    })
}

#[no_mangle]
pub unsafe extern "C" fn reknix_pause(client: *mut reknix_client, now: f64) {
    with(client, (), |c| c.pause(now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_resume(client: *mut reknix_client, now: f64) {
    with(client, (), |c| c.resume(now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_close(client: *mut reknix_client, now: f64) {
    with(client, (), |c| c.close(now));
}

#[no_mangle]
pub unsafe extern "C" fn reknix_save(client: *mut reknix_client, len: *mut usize) -> *const u8 {
    let saved = with(client, None, |c| {
        c.save().map(|blob| (blob.as_ptr(), blob.len()))
    });
    bytes(saved, len)
}

#[no_mangle]
pub unsafe extern "C" fn reknix_pending(client: *mut reknix_client) -> usize {
    with(client, 0, |c| c.pending())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: f64 = 1_790_000_000.0;

    unsafe fn new() -> *mut reknix_client {
        reknix_new(
            c"g".as_ptr(),
            c"linux".as_ptr(),
            c"1.0".as_ptr(),
            ptr::null(),
            0.0,
            0,
            [9u8; 16].as_ptr(),
        )
    }

    #[test]
    fn the_whole_loop() {
        unsafe {
            let c = new();
            reknix_load(c, ptr::null(), 0, T);
            assert_eq!(reknix_has_consent(c), 0);
            reknix_set_consent(c, 1, T);
            assert_eq!(reknix_has_consent(c), 1);
            reknix_begin(c, c"level_end".as_ptr());
            reknix_param_int(c, c"level".as_ptr(), 3);
            reknix_param_float(c, c"time".as_ptr(), 1.5);
            reknix_param_bool(c, c"won".as_ptr(), 1);
            reknix_param_str(c, c"name".as_ptr(), c"\xffx".as_ptr());
            reknix_end(c, T);
            reknix_track(c, c"plain".as_ptr(), T);
            assert_eq!(reknix_pending(c), 3);

            reknix_flush(c, T);
            let mut len = 0;
            let body = reknix_poll(c, T, &mut len);
            let body = CStr::from_ptr(body).to_str().unwrap();
            assert_eq!(body.len(), len);
            assert!(body.contains(
                "\"params\":{\"level\":3,\"time\":1.5,\"won\":true,\"name\":\"\u{fffd}x\"}"
            ));
            assert!(reknix_poll(c, T, &mut len).is_null() && len == 0);

            assert_eq!(reknix_response(c, -1, T), 3);
            reknix_pause(c, T);
            reknix_resume(c, T + 1.0);
            assert!(!reknix_poll(c, T + 100.0, ptr::null_mut()).is_null());
            assert_eq!(reknix_response(c, 200, T), 1);
            assert_eq!(reknix_response(c, 200, T), 0);
            reknix_close(c, T);
            let blob = reknix_save(c, &mut len);
            assert!(!blob.is_null() && len > 0);
            let blob = std::slice::from_raw_parts(blob, len).to_vec();
            assert!(reknix_save(c, &mut len).is_null() && len == 0);
            reknix_free(c);

            let again = new();
            reknix_load(again, blob.as_ptr(), blob.len(), T);
            assert_eq!(reknix_has_consent(again), 1);
            assert_eq!(reknix_pending(again), 2);
            reknix_free(again);
        }
    }

    #[test]
    fn no_client_without_a_seed() {
        for seed in [ptr::null(), [0u8; 16].as_ptr()] {
            let c = unsafe {
                reknix_new(
                    c"g".as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    0.0,
                    0,
                    seed,
                )
            };
            assert!(c.is_null());
        }
    }

    #[test]
    fn null_is_safe_everywhere() {
        unsafe {
            let c = ptr::null_mut();
            let mut len = 1;
            reknix_load(c, ptr::null(), 10, T);
            reknix_set_consent(c, 1, T);
            reknix_track(c, ptr::null(), T);
            reknix_begin(c, ptr::null());
            reknix_param_int(c, ptr::null(), 1);
            reknix_param_float(c, ptr::null(), 1.0);
            reknix_param_bool(c, ptr::null(), 1);
            reknix_param_str(c, ptr::null(), ptr::null());
            reknix_end(c, T);
            reknix_flush(c, T);
            reknix_pause(c, T);
            reknix_resume(c, T);
            reknix_close(c, T);
            assert!(reknix_poll(c, T, &mut len).is_null() && len == 0);
            assert!(reknix_save(c, ptr::null_mut()).is_null());
            assert_eq!(reknix_response(c, 200, T), 0);
            assert_eq!(reknix_has_consent(c) as usize + reknix_pending(c), 0);
            reknix_free(c);

            let c = reknix_new(
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                f64::NAN,
                1,
                [1u8; 16].as_ptr(),
            );
            reknix_set_consent(c, 1, f64::NAN);
            reknix_track(c, ptr::null(), T);
            reknix_begin(c, c"a".as_ptr());
            reknix_param_str(c, ptr::null(), ptr::null());
            reknix_end(c, T);
            assert_eq!(reknix_pending(c), 2);
            assert!(reknix_poll(c, T + 100.0, &mut len).is_null(), "no game id");
            reknix_free(c);
        }
    }
}
