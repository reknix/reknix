/* Calls every function of reknix.h once. MIT licence.
 * Build and run it like examples/minimal.c: it returns 0 when all is well. */
#undef NDEBUG
#include <assert.h>
#include <stddef.h>

#include "reknix.h"

int main(void) {
    const uint8_t seed[16] = {1};
    const uint8_t zero[16] = {0};
    const double now = 1790000000.0;
    size_t len = 0;

    assert(!reknix_new("g", "linux", "1.0", "", 0, 0, NULL));
    assert(!reknix_new("g", "linux", "1.0", "", 0, 0, zero));
    reknix_client *client = reknix_new("g", "linux", "1.0", "", 0, 0, seed);
    assert(client);
    reknix_load(client, NULL, 0, now);
    assert(!reknix_has_consent(client));
    reknix_set_consent(client, 1, now);
    assert(reknix_has_consent(client));

    reknix_track(client, "plain", now);
    reknix_begin(client, "with_params");
    reknix_param_int(client, "int", 1);
    reknix_param_float(client, "float", 1.5);
    reknix_param_bool(client, "bool", 1);
    reknix_param_str(client, "str", "text");
    reknix_end(client, now);
    assert(reknix_pending(client) == 3); /* with session_start */

    reknix_flush(client, now);
    const char *body = reknix_poll(client, now, &len);
    assert(body && len > 0 && body[len] == '\0');
    assert(reknix_response(client, 200, now) == REKNIX_SENT);
    assert(reknix_response(client, 200, now) == REKNIX_IGNORED);

    reknix_pause(client, now);
    reknix_resume(client, now + 1);
    reknix_close(client, now + 2);
    const uint8_t *blob = reknix_save(client, &len);
    assert(blob && len > 0);

    reknix_client *again = reknix_new("g", "linux", "1.0", "", 0, 0, seed);
    assert(again);
    reknix_load(again, blob, len, now + 3);
    assert(reknix_has_consent(again));
    assert(reknix_pending(again) == 2); /* session_end, session_start */

    reknix_free(again);
    reknix_free(client);
    return 0;
}
