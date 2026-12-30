/* libc functions Rust's std and crates name that no PS5 module provides. */
#include <stddef.h>
#include <stdint.h>

extern void arc4random_buf(void *buf, size_t nbytes);
extern int pipe(int fds[2]);
extern int accept(int s, void *addr, void *len);
extern int fcntl(int fd, int cmd, ...);
extern int setsockopt(int s, int level, int optname, const void *optval, unsigned int optlen);
extern int __real_ioctl(int fd, unsigned long req, ...);
extern int *__error(void);

#define PS5_F_SETFD 2
#define PS5_F_GETFL 3
#define PS5_F_SETFL 4
#define PS5_FD_CLOEXEC 1
#define PS5_O_NONBLOCK 0x0004
#define PS5_O_CLOEXEC 0x00100000
#define PS5_SOCK_CLOEXEC 0x10000000
#define PS5_SOCK_NONBLOCK 0x20000000
#define PS5_FIONBIO 0x8004667eUL
#define PS5_SOL_SOCKET 0xffff
#define PS5_SO_NBIO 0x1200
#define PS5_ENOSYS 78

/* PS5 libkernel blocks ioctl(FIONBIO) with EPERM, breaking Rust std::net::set_nonblocking().
 * Fall back to fcntl(F_SETFL, O_NONBLOCK) and PS5 setsockopt(SO_NBIO). */
int __wrap_ioctl(int fd, unsigned long req, void *arg)
{
    int rc = __real_ioctl(fd, req, arg);
    if (rc == 0)
        return 0;
    if (req == PS5_FIONBIO && arg != NULL) {
        int nb = *(int *)arg ? 1 : 0;
        int fl = fcntl(fd, PS5_F_GETFL, 0);
        if (fl >= 0) {
            int nfl = nb ? (fl | PS5_O_NONBLOCK) : (fl & ~PS5_O_NONBLOCK);
            if (fcntl(fd, PS5_F_SETFL, nfl) == 0)
                return 0;
        }
        if (setsockopt(fd, PS5_SOL_SOCKET, PS5_SO_NBIO, &nb, sizeof(nb)) == 0)
            return 0;
    }
    return rc;
}

int getrandom(void *buf, size_t buflen, unsigned int flags)
{
    (void)flags;
    arc4random_buf(buf, buflen);
    return (int)buflen;
}

int pthread_setname_np(void *thread, const char *name)
{
    (void)thread;
    (void)name;
    return 0;
}

int dl_iterate_phdr(void *callback, void *data)
{
    (void)callback;
    (void)data;
    return 0;
}

int bcmp(const void *a, const void *b, size_t n)
{
    const unsigned char *p = a, *q = b;
    for (size_t i = 0; i < n; i++)
        if (p[i] != q[i])
            return 1;
    return 0;
}

int pipe2(int fds[2], int flags)
{
    if (pipe(fds) != 0)
        return -1;
    for (int i = 0; i < 2; i++) {
        if (flags & PS5_O_CLOEXEC)
            fcntl(fds[i], PS5_F_SETFD, PS5_FD_CLOEXEC);
        if (flags & PS5_O_NONBLOCK)
            fcntl(fds[i], PS5_F_SETFL, fcntl(fds[i], PS5_F_GETFL) | PS5_O_NONBLOCK);
    }
    return 0;
}

/* Real accept4 via accept + fcntl so Rust TcpListener::accept works on PS5! */
int accept4(int s, void *addr, void *len, int flags)
{
    int fd = accept(s, addr, len);
    if (fd < 0)
        return fd;
    if (flags & PS5_SOCK_CLOEXEC)
        fcntl(fd, PS5_F_SETFD, PS5_FD_CLOEXEC);
    if (flags & PS5_SOCK_NONBLOCK)
        fcntl(fd, PS5_F_SETFL, fcntl(fd, PS5_F_GETFL) | PS5_O_NONBLOCK);
    return fd;
}

static int unsupported(void)
{
    *__error() = PS5_ENOSYS;
    return -1;
}

int getpeereid(int s, void *uid, void *gid) { (void)s; (void)uid; (void)gid; return unsupported(); }
int killpg(int pgrp, int sig) { (void)pgrp; (void)sig; return unsupported(); }
int mkfifo(const char *path, unsigned mode) { (void)path; (void)mode; return unsupported(); }
int setgid(unsigned gid) { (void)gid; return unsupported(); }

/* Imported by std but left NULL on the console. */
int fork(void) { return unsupported(); }
int chroot(const char *path) { (void)path; return unsupported(); }
int setsid(void) { return unsupported(); }
int symlink(const char *target, const char *path) { (void)target; (void)path; return unsupported(); }
long readlink(const char *path, char *buf, size_t size) { (void)path; (void)buf; (void)size; return unsupported(); }
int mkstemp(char *template_) { (void)template_; return unsupported(); }
const char *gai_strerror(int code) { (void)code; return "name resolution error"; }
int setpgid(int pid, int pgid) { (void)pid; (void)pgid; return unsupported(); }
int linkat(int fd1, const char *p1, int fd2, const char *p2, int flag) { (void)fd1; (void)p1; (void)fd2; (void)p2; (void)flag; return unsupported(); }
int chown(const char *path, unsigned uid, unsigned gid) { (void)path; (void)uid; (void)gid; return unsupported(); }
int lchown(const char *path, unsigned uid, unsigned gid) { (void)path; (void)uid; (void)gid; return unsupported(); }
int fchown(int fd, unsigned uid, unsigned gid) { (void)fd; (void)uid; (void)gid; return unsupported(); }
int posix_spawn(void *pid, const char *path, const void *fa, const void *attrp, char *const argv[], char *const envp[]) {
    (void)pid; (void)path; (void)fa; (void)attrp; (void)argv; (void)envp; return PS5_ENOSYS;
}
int posix_spawnp(void *pid, const char *file, const void *fa, const void *attrp, char *const argv[], char *const envp[]) {
    (void)pid; (void)file; (void)fa; (void)attrp; (void)argv; (void)envp; return PS5_ENOSYS;
}

/*
 * std built for FreeBSD 11 (the PS5's ABI) names stat@FBSD_1.0 and friends;
 * ps5-link.sh binds those names here.
 */
struct stat;
struct dirent;
typedef struct _dirdesc DIR;
extern int stat(const char *path, struct stat *sb);
extern int lstat(const char *path, struct stat *sb);
extern int fstat(int fd, struct stat *sb);
extern int fstatat(int fd, const char *path, struct stat *sb, int flag);
extern struct dirent *readdir(DIR *dir);

int rustudio_stat11(const char *path, struct stat *sb) { return stat(path, sb); }
int rustudio_lstat11(const char *path, struct stat *sb) { return lstat(path, sb); }
int rustudio_fstat11(int fd, struct stat *sb) { return fstat(fd, sb); }
int rustudio_fstatat11(int fd, const char *path, struct stat *sb, int flag) { return fstatat(fd, path, sb, flag); }
struct dirent *rustudio_readdir11(DIR *dir) { return readdir(dir); }

typedef void (*PFN_vkVoidFunction)(void);
extern PFN_vkVoidFunction vk_icdGetInstanceProcAddr(void *instance, const char *name);

PFN_vkVoidFunction vkGetInstanceProcAddr(void *instance, const char *name)
{
    return vk_icdGetInstanceProcAddr(instance, name);
}
