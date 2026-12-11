#define _XOPEN_SOURCE 700

#include "bridge.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

#define CL_FRAME_LIMIT (128 * 1024)

static int64_t milliseconds(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (int64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static int make_pipe(int pair[2]) {
    if (pipe(pair) < 0) return 0;
    // 启动 GUI 时仍可能没有打开标准输入，私有描述符必须与标准流分离。
    for (int i = 0; i < 2; ++i) {
        int fd = fcntl(pair[i], F_DUPFD_CLOEXEC, 3);
        close(pair[i]);
        pair[i] = fd;
        if (fd < 0) {
            close(pair[1 - i]);
            return 0;
        }
    }
    return 1;
}

int cloudleaf_settings_open(CloudleafSettings *settings, const char *executable) {
    int input[2], output[2];
    *settings = (CloudleafSettings){.input = -1, .output = -1};
    char *path = realpath(executable, NULL);
    if (!path) return 0;
    char *slash = strrchr(path, '/');
    if (!slash) { free(path); return 0; }
    static const char name[] = "cloudleaf-translation-panel";
    const size_t prefix = (size_t)(slash - path + 1);
    char *neighbor = malloc(prefix + sizeof(name));
    if (neighbor) {
        memcpy(neighbor, path, prefix);
        memcpy(neighbor + prefix, name, sizeof(name));
    }
    free(path);
    if (!neighbor) return 0;
    if (!make_pipe(input)) { free(neighbor); return 0; }
    if (!make_pipe(output)) { close(input[0]); close(input[1]); free(neighbor); return 0; }
    posix_spawn_file_actions_t actions;
    int init = posix_spawn_file_actions_init(&actions);
    int error = init;
    if (!error) error = posix_spawn_file_actions_adddup2(&actions, input[0], STDIN_FILENO);
    if (!error) error = posix_spawn_file_actions_adddup2(&actions, output[1], STDOUT_FILENO);
    if (!error) error = posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
    if (!error) {
        char *args[] = {neighbor, "--native-settings", NULL};
        error = posix_spawn(&settings->pid, neighbor, &actions, NULL, args, environ);
    }
    if (!init) posix_spawn_file_actions_destroy(&actions);
    close(input[0]);
    close(output[1]);
    free(neighbor);
    if (error) { close(input[1]); close(output[0]); return 0; }
    settings->input = input[1];
    settings->output = output[0];
    if (fcntl(settings->input, F_SETFL, O_NONBLOCK) < 0 ||
        fcntl(settings->output, F_SETFL, O_NONBLOCK) < 0) {
        cloudleaf_settings_close(settings);
        return 0;
    }
    signal(SIGPIPE, SIG_IGN);
    return 1;
}

static int transfer(int fd, void *bytes, size_t length, int writing, int64_t deadline, int *timed_out) {
    size_t offset = 0;
    while (offset < length) {
        const int64_t remaining = deadline - milliseconds();
        if (remaining <= 0) {
            if (timed_out) *timed_out = 1;
            return 0;
        }
        struct pollfd item = {.fd = fd, .events = writing ? POLLOUT : POLLIN};
        int ready = poll(&item, 1, (int)remaining);
        if (ready < 0 && errno == EINTR) continue;
        if (ready == 0) {
            if (timed_out) *timed_out = 1;
            return 0;
        }
        if (ready < 0) return 0;
        ssize_t amount = writing ? write(fd, (char *)bytes + offset, length - offset)
                                 : read(fd, (char *)bytes + offset, length - offset);
        if (amount < 0 && (errno == EAGAIN || errno == EINTR)) continue;
        if (amount <= 0) return 0;
        offset += (size_t)amount;
    }
    return 1;
}

static int send_frame(int fd, const char *data, size_t size, int64_t deadline, int *timed_out) {
    uint8_t header[] = {(uint8_t)(size >> 24), (uint8_t)(size >> 16), (uint8_t)(size >> 8), (uint8_t)size};
    return transfer(fd, header, sizeof(header), 1, deadline, timed_out) &&
           transfer(fd, (void *)data, size, 1, deadline, timed_out);
}

char *cloudleaf_settings_exchange_timeout(CloudleafSettings *settings, const char *json, size_t length,
                                          const char *secret, size_t secret_length, int timeout_ms) {
    if (timeout_ms < CL_TIMEOUT_FAST_MS) timeout_ms = CL_TIMEOUT_FAST_MS;
    if (timeout_ms > 30000) timeout_ms = 30000;
    settings->last_timed_out = 0;
    const int64_t deadline = milliseconds() + timeout_ms;
    int timed_out = 0;
    uint8_t header[4];
    if (settings->pid <= 0 || !length || length > CL_FRAME_LIMIT || secret_length > CL_SECRET_LIMIT) {
        return NULL;
    }
    if (!send_frame(settings->input, json, length, deadline, &timed_out) ||
        (secret_length && !send_frame(settings->input, secret, secret_length, deadline, &timed_out)) ||
        !transfer(settings->output, header, sizeof(header), 0, deadline, &timed_out)) {
        // 超时或传输中断后立即断开并回收旧子进程，防止迟到回执导致后续帧错位或重复执行。
        cloudleaf_settings_close(settings);
        settings->last_timed_out = timed_out;
        return NULL;
    }
    const size_t size = ((size_t)header[0] << 24) | ((size_t)header[1] << 16) |
                        ((size_t)header[2] << 8) | header[3];
    if (!size || size > CL_FRAME_LIMIT) {
        cloudleaf_settings_close(settings);
        return NULL;
    }
    char *result = malloc(size + 1);
    if (!result) {
        cloudleaf_settings_close(settings);
        return NULL;
    }
    if (!transfer(settings->output, result, size, 0, deadline, &timed_out) || memchr(result, 0, size)) {
        free(result);
        cloudleaf_settings_close(settings);
        settings->last_timed_out = timed_out;
        return NULL;
    }
    result[size] = 0;
    return result;
}

char *cloudleaf_settings_exchange(CloudleafSettings *settings, const char *json, size_t length,
                                  const char *secret, size_t secret_length) {
    return cloudleaf_settings_exchange_timeout(settings, json, length, secret, secret_length, CL_TIMEOUT_FAST_MS);
}

void cloudleaf_settings_close(CloudleafSettings *settings) {
    if (settings->pid <= 0) return;
    close(settings->input);
    close(settings->output);
    const int64_t deadline = milliseconds() + 4250;
    for (;;) {
        pid_t result = waitpid(settings->pid, NULL, WNOHANG);
        if (result == settings->pid || (result < 0 && errno == ECHILD)) break;
        if (milliseconds() >= deadline) {
            kill(settings->pid, SIGKILL);
            while (waitpid(settings->pid, NULL, 0) < 0 && errno == EINTR) {}
            break;
        }
        nanosleep(&(struct timespec){.tv_nsec = 10000000}, NULL);
    }
    *settings = (CloudleafSettings){.input = -1, .output = -1};
}

void cloudleaf_settings_clear(char *secret, size_t length) {
    volatile char *bytes = secret;
    while (length--) *bytes++ = 0;
}
