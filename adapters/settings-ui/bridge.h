#ifndef CLOUDLEAF_SETTINGS_BRIDGE_H
#define CLOUDLEAF_SETTINGS_BRIDGE_H

#include <stddef.h>
#include <sys/types.h>

#define CL_SECRET_LIMIT 2560

typedef struct {
    pid_t pid;
    int input;
    int output;
} CloudleafSettings;

int cloudleaf_settings_open(CloudleafSettings *settings, const char *executable);
char *cloudleaf_settings_exchange(CloudleafSettings *settings, const char *json, size_t length,
                                  const char *secret, size_t secret_length);
void cloudleaf_settings_close(CloudleafSettings *settings);
void cloudleaf_settings_clear(char *secret, size_t length);

#endif
