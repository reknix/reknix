/* The whole loop of a game that uses reknix. Replace http_post() with your HTTP
 * client; as it is, it prints the request and answers 200. */
#define _CRT_RAND_S /* rand_s() on Windows */
#define _CRT_SECURE_NO_WARNINGS
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h> /* MoveFileExA() */
#endif

#include "reknix.h"

#define SAVE_FILE "reknix.bin"
#define SAVE_TEMP SAVE_FILE ".tmp"

/* ---- FILL THIS IN ----------------------------------------------------------
 * POST `body` to https://your-server/api/v1/events with the headers
 * "Content-Type: application/json" and "X-Game-Key: <your game key>".
 * Return the HTTP status, or 0 when there was no connection. Do not block a
 * frame here: a real game starts the request and calls reknix_response() when
 * it ends. */
static int http_post(const char *body, size_t len) {
    printf("%.*s\n", (int)len, body);
    return 200;
}
/* -------------------------------------------------------------------------- */

static void random_bytes(uint8_t *out, size_t count) {
#ifdef _WIN32
    for (size_t i = 0; i < count; i++) {
        unsigned int value = 0;
        rand_s(&value);
        out[i] = (uint8_t)value;
    }
#else
    FILE *file = fopen("/dev/urandom", "rb");
    if (!file || fread(out, 1, count, file) != count) {
        exit(1);
    }
    fclose(file);
#endif
}

static double now(void) { return (double)time(NULL); }

static void load(reknix_client *client) {
    static uint8_t blob[1 << 20];
    size_t len = 0;
    FILE *file = fopen(SAVE_FILE, "rb");
    if (file) {
        len = fread(blob, 1, sizeof blob, file);
        fclose(file);
    }
    reknix_load(client, blob, len, now());
}

/* rename() that also replaces an old file on Windows. */
static void replace_file(const char *from, const char *to) {
#ifdef _WIN32
    MoveFileExA(from, to, MOVEFILE_REPLACE_EXISTING);
#else
    rename(from, to);
#endif
}

/* Writes a second file first, so that a crash cannot leave half a file. */
static void save(reknix_client *client) {
    size_t len;
    const uint8_t *blob = reknix_save(client, &len);
    if (blob) {
        FILE *file = fopen(SAVE_TEMP, "wb");
        if (file) {
            int written = fwrite(blob, 1, len, file) == len;
            written = fclose(file) == 0 && written;
            if (written) {
                replace_file(SAVE_TEMP, SAVE_FILE);
            }
        }
    }
}

/* Once per frame. */
static void update(reknix_client *client) {
    size_t len;
    const char *body = reknix_poll(client, now(), &len);
    if (body) {
        reknix_response(client, http_post(body, len), now());
    }
    save(client);
}

int main(void) {
    uint8_t seed[16];
    random_bytes(seed, sizeof seed);
    reknix_client *client = reknix_new("my-game", "linux", "1.0", "", 30, 0, seed);
    if (!client) {
        return 1;
    }
    load(client);
    reknix_set_consent(client, 1, now()); /* after the player agrees */

    reknix_begin(client, "level_end");
    reknix_param_int(client, "level", 3);
    reknix_param_bool(client, "won", 1);
    reknix_param_str(client, "name", "Lava \"cave\"");
    reknix_end(client, now());
    update(client); /* in the game loop */

    reknix_close(client, now()); /* when the game quits */
    update(client);

    int left = (int)reknix_pending(client);
    reknix_free(client);
    return left == 0 ? 0 : 1;
}
