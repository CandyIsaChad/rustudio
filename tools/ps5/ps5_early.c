/*
 * Rustudio PS5 start-up (.preinit_array):
 * - Creates /data/rustudio and opens /data/rustudio/rustudio.log
 * - Sets XDG/HOME/MESA_SHADER_CACHE_DIR to /data/rustudio
 * - Checks /app0/imports.txt for unresolved imports
 * - Preloads libSceKeyboard (0x0106) and libSceMouse (0x00a9)
 * - Installs crash signal handler with eboot+offset stack trace & PS5 toast
 */
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define RUSTUDIO_DIR "/data/rustudio"
#define RUSTUDIO_LOG RUSTUDIO_DIR "/rustudio.log"
#define TITLE_ID "PPSA98778"

#define EBOOT_BASE 0x400000ULL
#define EBOOT_END  0x20000000ULL

int sceKernelSendNotificationRequest(int device, void *request, size_t size, int blocking);
int sceKernelQueryMemoryProtection(void *addr, void **start, void **end, uint32_t *prot);
int sceKernelLoadStartModule(const char *path, size_t argc, const void *argv, uint32_t flags,
                             void *opt, int *result);
int sceKernelDlsym(int handle, const char *symbol, void **address);
int sceKernelGetModuleList(int *handles, size_t count, size_t *actual);
int sceKernelGetModuleInfo(int handle, void *info);
int sceSysmoduleLoadModule(uint16_t id);

int sceKeyboardInit(void);
int sceKeyboardOpen(int user, int type, int index, const void *param);
int sceKeyboardRead(int handle, void *data, int count);
int sceKeyboardClose(int handle);
int sceMouseInit(void);
int sceMouseOpen(int user, int type, int index, const void *param);
int sceMouseRead(int handle, void *data, int count);
int sceMouseClose(int handle);

static const char *volatile g_stage = "start-up";
static int g_log_fd = -1;
static uint64_t g_eboot_base = 0x400000ULL;
static uint64_t g_eboot_end = 0x20000000ULL;
static char g_missing_names[4096] = " ";

static void ps5_notify_raw(const char *message)
{
    static uint8_t request[0xc30];
    memset(request, 0, sizeof(request));
    snprintf((char *)request + 0x2d, 1024, "%s", message);
    sceKernelSendNotificationRequest(0, request, sizeof(request), 0);
}

void rustudio_ps5_notify(const char *message)
{
    ps5_notify_raw(message);
}

void rustudio_ps5_log(const char *text)
{
    if (g_log_fd < 0)
        return;
    size_t n = strlen(text);
    (void)!write(g_log_fd, text, n);
    if (n == 0 || text[n - 1] != '\n')
        (void)!write(g_log_fd, "\n", 1);
}

static void logf_(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void logf_(const char *fmt, ...)
{
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    rustudio_ps5_log(buf);
}

void rustudio_ps5_stage(const char *name)
{
    g_stage = name;
    logf_("Rustudio PS5: stage: %s", name);
}

int rustudio_ps5_import_missing(const char *name)
{
    char key[160];
    snprintf(key, sizeof(key), " %s ", name);
    return strstr(g_missing_names, key) != NULL;
}

struct hid_api {
    const char *what;
    uint16_t sysmodule;
    const char *module;
    const char *names[4];
    int (*init)(void);
    int (*open)(int user, int type, int index, const void *param);
    int (*read)(int handle, void *data, int count);
    int (*close)(int handle);
    int loaded;
};

static struct hid_api g_hid_apis[2] = {
    { "keyboard", 0x0106, "libSceKeyboard",
      { "sceKeyboardInit", "sceKeyboardOpen", "sceKeyboardRead", "sceKeyboardClose" },
      NULL, NULL, NULL, NULL, 0 },
    { "mouse", 0x00a9, "libSceMouse",
      { "sceMouseInit", "sceMouseOpen", "sceMouseRead", "sceMouseClose" },
      NULL, NULL, NULL, NULL, 0 },
};
static int g_hid_preload_rc[2];

static void hid_imports(int which, void *fns[4])
{
    void *volatile v[4];
    if (which == 0) {
        v[0] = (void *)sceKeyboardInit;
        v[1] = (void *)sceKeyboardOpen;
        v[2] = (void *)sceKeyboardRead;
        v[3] = (void *)sceKeyboardClose;
    } else {
        v[0] = (void *)sceMouseInit;
        v[1] = (void *)sceMouseOpen;
        v[2] = (void *)sceMouseRead;
        v[3] = (void *)sceMouseClose;
    }
    for (int i = 0; i < 4; i++)
        fns[i] = v[i];
}

static int find_module(const char *module)
{
    static int handles[512];
    size_t count = 0;
    int rc = sceKernelGetModuleList(handles, sizeof(handles) / sizeof(handles[0]), &count);
    if (rc != 0)
        return -1;
    static const uint64_t sizes[] = { 0x160, 0x168, 0x1a0, 0x1a8 };
    for (size_t i = 0; i < count; i++) {
        for (size_t k = 0; k < sizeof(sizes) / sizeof(sizes[0]); k++) {
            struct { uint64_t size; char name[256]; uint8_t rest[0x400]; } info;
            memset(&info, 0, sizeof(info));
            info.size = sizes[k];
            if (sceKernelGetModuleInfo(handles[i], &info) != 0)
                continue;
            if (strstr(info.name, module))
                return handles[i];
            break;
        }
    }
    return -1;
}

int rustudio_ps5_hid_load(int which)
{
    if (which < 0 || which > 1)
        return -1;
    struct hid_api *api = &g_hid_apis[which];
    if (api->loaded)
        return api->loaded > 0 ? 0 : -1;
    api->loaded = -1;

    if (g_hid_preload_rc[which] != 0 && !rustudio_ps5_import_missing("sceSysmoduleLoadModule"))
        logf_("Rustudio PS5: %s sysmodule %#x -> %#x", api->what, api->sysmodule,
              sceSysmoduleLoadModule(api->sysmodule));

    void *fns[4] = { NULL };
    hid_imports(which, fns);
    if (!(fns[0] && fns[1] && fns[2])) {
        int handle = find_module(api->module);
        if (handle < 0) {
            char path[96];
            snprintf(path, sizeof(path), "/system/common/lib/%s.sprx", api->module);
            handle = sceKernelLoadStartModule(path, 0, NULL, 0, NULL, NULL);
            if (handle < 0)
                return -1;
        }
        for (int i = 0; i < 4; i++)
            sceKernelDlsym(handle, api->names[i], &fns[i]);
    }
    api->init = (int (*)(void))fns[0];
    api->open = (int (*)(int, int, int, const void *))fns[1];
    api->read = (int (*)(int, void *, int))fns[2];
    api->close = (int (*)(int))fns[3];
    if (!(api->init && api->open && api->read))
        return -1;
    api->loaded = 1;
    return 0;
}

int rustudio_ps5_hid_init(int which)
{
    return (which >= 0 && which <= 1 && g_hid_apis[which].init) ? g_hid_apis[which].init() : -1;
}

int rustudio_ps5_hid_open(int which, int user, int index, const void *param)
{
    return (which >= 0 && which <= 1 && g_hid_apis[which].open)
        ? g_hid_apis[which].open(user, 0, index, param) : -1;
}

int rustudio_ps5_hid_read(int which, int handle, void *data, int count)
{
    return (which >= 0 && which <= 1 && g_hid_apis[which].read)
        ? g_hid_apis[which].read(handle, data, count) : -1;
}

static void write_str(const char *s)
{
    (void)!write(g_log_fd >= 0 ? g_log_fd : STDERR_FILENO, s, strlen(s));
}

static void crash_handler(int sig, siginfo_t *info, void *context)
{
    static volatile sig_atomic_t in_handler;
    char buf[256];
    if (in_handler)
        _exit(128 + sig);
    in_handler = 1;

    const uint64_t *ctx = (const uint64_t *)context;
    uint64_t rip = ctx[0xe0 / 8], rsp = ctx[0xf8 / 8], rbp = ctx[0x88 / 8];
    snprintf(buf, sizeof(buf),
             "\n*** Rustudio crashed: sig=%d fault=%p stage=%s\n"
             "*** base=%#lx rip=%#lx rsp=%#lx rbp=%#lx (eboot+%#lx)\n",
             sig, info->si_addr, g_stage, (unsigned long)g_eboot_base, (unsigned long)rip,
             (unsigned long)rsp, (unsigned long)rbp, (unsigned long)(rip - g_eboot_base));
    write_str(buf);

    char toast[200];
    snprintf(toast, sizeof(toast), "Rustudio crashed: sig %d @ eboot+%#lx (%s)",
             sig, (unsigned long)(rip - g_eboot_base), g_stage);
    ps5_notify_raw(toast);

    if (rsp >= 0x100000 && (rsp & 7) == 0) {
        const uint64_t *sp = (const uint64_t *)rsp;
        for (int i = 0, found = 0; i < 256 && found < 24; i++) {
            if (sp[i] >= g_eboot_base && sp[i] < g_eboot_end) {
                snprintf(buf, sizeof(buf), "***   stack[%d] eboot+%#lx\n",
                         i, (unsigned long)(sp[i] - g_eboot_base));
                write_str(buf);
                found++;
            }
        }
    }
    _exit(128 + sig);
}

static void install_crash_handler(void)
{
    static uint8_t alt_stack[64 * 1024] __attribute__((aligned(16)));
    stack_t ss = { .ss_sp = alt_stack, .ss_size = sizeof(alt_stack) };
    sigaltstack(&ss, NULL);

    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_sigaction = crash_handler;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&sa.sa_mask);
    const int signals[] = { SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT, SIGSYS, SIGTRAP, SIGEMT };
    for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++)
        sigaction(signals[i], &sa, NULL);
}

static void report_unresolved_imports(void)
{
    static const char *const paths[] = {
        "/app0/imports.txt",
        "/data/homebrew/" TITLE_ID "/imports.txt",
    };
    int fd = -1;
    for (size_t i = 0; fd < 0 && i < sizeof(paths) / sizeof(paths[0]); i++)
        fd = open(paths[i], O_RDONLY);
    if (fd < 0) {
        logf_("Rustudio PS5: can't open imports.txt (errno=%d)", errno);
        return;
    }
    static char filebuf[65536];
    ssize_t total = 0;
    while (total < (ssize_t)sizeof(filebuf) - 1) {
        ssize_t n = read(fd, filebuf + total, sizeof(filebuf) - 1 - (size_t)total);
        if (n <= 0)
            break;
        total += n;
    }
    close(fd);
    filebuf[total] = '\0';

    char list[512] = "";
    int checked = 0, missing = 0;
    char *p = filebuf;
    while (*p) {
        char *end = NULL;
        unsigned long offset = strtoul(p, &end, 16);
        if (end == p) {
            while (*p && *p != '\n') p++;
            if (*p == '\n') p++;
            continue;
        }
        p = end;
        while (*p == ' ' || *p == '\t') p++;
        char *name_start = p;
        while (*p && *p != '\n' && *p != '\r' && *p != ' ') p++;
        size_t nlen = (size_t)(p - name_start);
        while (*p && *p != '\n') p++;
        if (*p == '\n') p++;
        if (nlen == 0 || nlen >= 128)
            continue;
        char name[128];
        memcpy(name, name_start, nlen);
        name[nlen] = '\0';

        void *q_start = NULL, *q_end = NULL;
        uint32_t q_prot = 0;
        uintptr_t addr = (uintptr_t)(g_eboot_base + offset);
        if (sceKernelQueryMemoryProtection((void *)addr, &q_start, &q_end, &q_prot) != 0)
            continue;
        checked++;
        if (*(const uint64_t *)addr == 0) {
            logf_("Rustudio PS5: unresolved import: %s", name);
            size_t used = strlen(g_missing_names);
            if (used + nlen + 2 < sizeof(g_missing_names))
                snprintf(g_missing_names + used, sizeof(g_missing_names) - used, "%s ", name);
            if (missing++ < 12)
                snprintf(list + strlen(list), sizeof(list) - strlen(list), "%s%s",
                         missing > 1 ? " " : "", name);
        }
    }
    logf_("Rustudio PS5: %d of %d imports unresolved (base=%#lx)",
          missing, checked, (unsigned long)g_eboot_base);
    if (missing) {
        char toast[600];
        snprintf(toast, sizeof(toast), "Rustudio: %d unresolved imports: %s", missing, list);
        ps5_notify_raw(toast);
    }
}

static void rustudio_ps5_early_init(void)
{
    mkdir(RUSTUDIO_DIR, 0777);
    mkdir(RUSTUDIO_DIR "/radv-shader-cache", 0777);
    mkdir(RUSTUDIO_DIR "/config", 0777);
    mkdir(RUSTUDIO_DIR "/data", 0777);
    mkdir(RUSTUDIO_DIR "/cache", 0777);

    g_log_fd = open(RUSTUDIO_LOG, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (g_log_fd >= 0) {
        dup2(g_log_fd, STDOUT_FILENO);
        dup2(g_log_fd, STDERR_FILENO);
    }

    void *t_start = NULL, *t_end = NULL;
    uint32_t t_prot = 0;
    if (sceKernelQueryMemoryProtection((void *)&rustudio_ps5_early_init, &t_start, &t_end, &t_prot) == 0 && t_start) {
        g_eboot_base = (uint64_t)(uintptr_t)t_start;
        g_eboot_end = g_eboot_base + 0x20000000ULL;
    }

    install_crash_handler();

    setenv("HOME", RUSTUDIO_DIR, 1);
    setenv("XDG_CONFIG_HOME", RUSTUDIO_DIR "/config", 1);
    setenv("XDG_DATA_HOME", RUSTUDIO_DIR "/data", 1);
    setenv("XDG_CACHE_HOME", RUSTUDIO_DIR "/cache", 1);
    setenv("MESA_SHADER_CACHE_DIR", RUSTUDIO_DIR "/radv-shader-cache", 1);
    setenv("MESA_DISK_CACHE_DATABASE", "1", 1);

    g_hid_preload_rc[0] = sceSysmoduleLoadModule(0x0106);
    g_hid_preload_rc[1] = sceSysmoduleLoadModule(0x00a9);

    logf_("Rustudio PS5: early_init uid=%d base=%#lx log_fd=%d kb=%#x mouse=%#x",
          (int)geteuid(), (unsigned long)g_eboot_base, g_log_fd,
          (unsigned)g_hid_preload_rc[0], (unsigned)g_hid_preload_rc[1]);
    report_unresolved_imports();
    rustudio_ps5_stage("constructors");
}

__attribute__((section(".preinit_array"), used))
static void (*const rustudio_ps5_preinit)(void) = rustudio_ps5_early_init;
