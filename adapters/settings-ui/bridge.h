#ifndef CLOUDLEAF_SETTINGS_BRIDGE_H
#define CLOUDLEAF_SETTINGS_BRIDGE_H

#include <stddef.h>
#include <sys/types.h>

#define CL_SECRET_LIMIT 2560
#define CL_TIMEOUT_FAST_MS 1500
#define CL_TIMEOUT_SECRET_MS 5000
#define CL_TIMEOUT_SLOW_MS 10000

typedef struct {
    pid_t pid;
    int input;
    int output;
    int last_timed_out;
} CloudleafSettings;

int cloudleaf_settings_open(CloudleafSettings *settings, const char *executable);
char *cloudleaf_settings_exchange(CloudleafSettings *settings, const char *json, size_t length,
                                  const char *secret, size_t secret_length);
char *cloudleaf_settings_exchange_timeout(CloudleafSettings *settings, const char *json, size_t length,
                                          const char *secret, size_t secret_length, int timeout_ms);
void cloudleaf_settings_close(CloudleafSettings *settings);
void cloudleaf_settings_clear(char *secret, size_t length);

#endif
