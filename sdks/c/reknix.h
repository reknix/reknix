/* reknix: game analytics client with no I/O. MIT licence.
 *
 * Your game brings the time, 16 random bytes, the HTTP request and the storage.
 * Store the bytes of reknix_save() so that a crash cannot leave half a file:
 * write a temporary file, then rename it over the old one.
 *
 * - `now` is seconds since 1970 (UTC), as from time(NULL).
 * - Strings are UTF-8 and end with NUL. NULL counts as "".
 * - Every function accepts a NULL client and does nothing.
 * - Use one client from one thread at a time.
 */
#ifndef REKNIX_H
#define REKNIX_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct reknix_client reknix_client;

/* What reknix_response() did with the batch. */
#define REKNIX_IGNORED 0 /* no batch was waiting, or consent was withdrawn */
#define REKNIX_SENT 1    /* the server took it */
#define REKNIX_REFUSED 2 /* dropped for good: check the settings */
#define REKNIX_RETRY 3   /* kept, sent again later */

/* game_id is cut to 64 characters, platform and app_version to 32, os_version
 * to 64.
 * send_every: seconds between batches, 0 for 30.
 * max_bytes: memory for waiting events, 0 for 64 KB (1 KB to 512 KB).
 * seed: 16 fresh random bytes on every launch. Ids come from them, so the same
 * bytes twice give the same ids. Returns NULL when seed is NULL or all zero. */
reknix_client *reknix_new(const char *game_id, const char *platform,
                          const char *app_version, const char *os_version,
                          double send_every, uint32_t max_bytes,
                          const uint8_t seed[16]);
void reknix_free(reknix_client *client);

/* Call once after reknix_new() with the bytes reknix_save() gave last time,
 * or NULL and 0. Damaged bytes are ignored. Events from before a game or system
 * update keep the platform and versions they happened on. */
void reknix_load(reknix_client *client, const uint8_t *blob, size_t len,
                 double now);

/* Nothing is recorded before consent. 0 deletes the player id and unsent
 * events. The choice is part of the saved bytes. */
void reknix_set_consent(reknix_client *client, int agreed, double now);
int reknix_has_consent(reknix_client *client);

/* An event without params. Names and keys are cut to 64 characters. An empty
 * name, "." and ".." are ignored. After reknix_close(), an event starts a new
 * session first. */
void reknix_track(reknix_client *client, const char *event_type, double now);

/* An event with params: begin, any number of params, end. Text values are cut
 * to 1024 characters. A param that would take the params over 8000 bytes is
 * left out. */
void reknix_begin(reknix_client *client, const char *event_type);
void reknix_param_int(reknix_client *client, const char *key, int64_t value);
void reknix_param_float(reknix_client *client, const char *key, double value);
void reknix_param_bool(reknix_client *client, const char *key, int value);
void reknix_param_str(reknix_client *client, const char *key,
                      const char *value);
void reknix_end(reknix_client *client, double now);

/* Send at the next poll instead of at the next interval. */
void reknix_flush(reknix_client *client, double now);

/* Call every frame. NULL means nothing is due. Otherwise POST the returned JSON
 * (NUL-terminated, *len bytes; len may be NULL) to <server>/api/v1/events with
 * the headers "Content-Type: application/json" and "X-Game-Key: <key>", then
 * call reknix_response(). The pointer stays valid until reknix_response()
 * or reknix_free(), so a request can run while the game does anything else. */
const char *reknix_poll(reknix_client *client, double now, size_t *len);

/* status: the HTTP status, or 0 for no connection, a timeout or a cancelled
 * request. Call it once for every body from reknix_poll(): no more are given
 * until then. */
int reknix_response(reknix_client *client, int status, double now);

/* The app went to the background (save and poll right after), came back, or is
 * closing (save after). If the player cancels the quit, just go on: the next
 * event starts a new session. */
void reknix_pause(reknix_client *client, double now);
void reknix_resume(reknix_client *client, double now);
void reknix_close(reknix_client *client, double now);

/* The bytes to store, or NULL. Call it every frame: it returns bytes at once
 * after consent, pause, close and a response, and at most every 5 seconds when
 * only new events wait, going by the last `now` you passed in. The pointer
 * stays valid until the next reknix_save() or reknix_free(). */
const uint8_t *reknix_save(reknix_client *client, size_t *len);

/* Events the server has not accepted yet. */
size_t reknix_pending(reknix_client *client);

#ifdef __cplusplus
}
#endif

#endif
