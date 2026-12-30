/* libc functions Rust's std and crates name that no PS5 module provides. */
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>

extern void arc4random_buf(void *buf, size_t nbytes);
extern int pipe(int fds[2]);
extern int dup(int oldd);
extern int dup2(int oldd, int newd);
extern int accept(int s, void *addr, void *len);
extern int access(const char *path, int mode);
extern int poll(void *fds, unsigned int nfds, int timeout);
extern long recvmsg(int s, void *msg, int flags);
extern int __real_fcntl(int fd, int cmd, ...);
extern int fcntl(int fd, int cmd, ...);
extern int setsockopt(int s, int level, int optname, const void *optval, unsigned int optlen);
extern int __real_ioctl(int fd, unsigned long req, ...);
extern int *__error(void);

#define PS5_F_DUPFD 0
#define PS5_F_GETFD 1
#define PS5_F_SETFD 2
#define PS5_F_GETFL 3
#define PS5_F_SETFL 4
#define PS5_F_DUPFD_CLOEXEC 17
#define PS5_FD_CLOEXEC 1
#define PS5_O_NONBLOCK 0x0004
#define PS5_O_CLOEXEC 0x00100000
#define PS5_SOCK_CLOEXEC 0x10000000
#define PS5_SOCK_NONBLOCK 0x20000000
#define PS5_FIONBIO 0x8004667eUL
#define PS5_SOL_SOCKET 0xffff
#define PS5_SO_NBIO 0x1200
#define PS5_AT_FDCWD (-100)
#define PS5_MSG_DONTWAIT 0x80
#define PS5_MSG_WAITFORONE 0x80000
#define PS5_EINVAL 22
#define PS5_ENOSYS 78

/* PS5 libkernel rejects fcntl(F_DUPFD_CLOEXEC / F_DUPFD) on sockets, breaking Rust try_clone(). */
int __wrap_fcntl(int fd, int cmd, ...)
{
    if (cmd == PS5_F_GETFD || cmd == PS5_F_GETFL)
        return __real_fcntl(fd, cmd);

    va_list ap;
    va_start(ap, cmd);
    uintptr_t arg = va_arg(ap, uintptr_t);
    va_end(ap);

    int rc = __real_fcntl(fd, cmd, arg);
    if (rc >= 0)
        return rc;
    if (cmd == PS5_F_DUPFD_CLOEXEC || cmd == PS5_F_DUPFD) {
        int nfd = dup(fd);
        if (nfd >= 0) {
            if (cmd == PS5_F_DUPFD_CLOEXEC)
                __real_fcntl(nfd, PS5_F_SETFD, (uintptr_t)PS5_FD_CLOEXEC);
            return nfd;
        }
    }
    return rc;
}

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

int dup3(int oldd, int newd, int flags)
{
    if (oldd == newd) {
        *__error() = PS5_EINVAL;
        return -1;
    }
    int fd = dup2(oldd, newd);
    if (fd < 0)
        return -1;
    if (flags & PS5_O_CLOEXEC)
        fcntl(fd, PS5_F_SETFD, PS5_FD_CLOEXEC);
    return fd;
}

struct ps5_timespec {
    long tv_sec;
    long tv_nsec;
};

int ppoll(void *fds, unsigned int nfds, const struct ps5_timespec *timeout, const void *sigmask)
{
    (void)sigmask;
    int ms = -1;
    if (timeout != NULL) {
        if (timeout->tv_sec < 0 || timeout->tv_nsec < 0) {
            *__error() = PS5_EINVAL;
            return -1;
        }
        long long total = (long long)timeout->tv_sec * 1000LL + (timeout->tv_nsec + 999999LL) / 1000000LL;
        ms = total > 2147483647LL ? 2147483647 : (int)total;
    }
    return poll(fds, nfds, ms);
}

struct ps5_msghdr {
    void *msg_name;
    unsigned int msg_namelen;
    void *msg_iov;
    int msg_iovlen;
    void *msg_control;
    unsigned int msg_controllen;
    int msg_flags;
};

struct ps5_mmsghdr {
    struct ps5_msghdr msg_hdr;
    long msg_len;
};

long recvmmsg(int s, struct ps5_mmsghdr *msgvec, size_t vlen, int flags, const struct ps5_timespec *timeout)
{
    (void)timeout;
    if (vlen == 0)
        return 0;
    int recv_flags = flags & ~PS5_MSG_WAITFORONE;
    size_t i = 0;
    for (; i < vlen; i++) {
        long n = recvmsg(s, &msgvec[i].msg_hdr, recv_flags);
        if (n < 0)
            return i > 0 ? (long)i : -1;
        msgvec[i].msg_len = n;
        if (flags & PS5_MSG_WAITFORONE)
            recv_flags |= PS5_MSG_DONTWAIT;
    }
    return (long)i;
}

static int unsupported(void)
{
    *__error() = PS5_ENOSYS;
    return -1;
}

int faccessat(int fd, const char *path, int mode, int flag)
{
    (void)flag;
    if (path != NULL && (fd == PS5_AT_FDCWD || path[0] == '/'))
        return access(path, mode);
    return unsupported();
}

int getpeereid(int s, void *uid, void *gid) { (void)s; (void)uid; (void)gid; return unsupported(); }
int killpg(int pgrp, int sig) { (void)pgrp; (void)sig; return unsupported(); }
int mkfifo(const char *path, unsigned mode) { (void)path; (void)mode; return unsupported(); }
int setgid(unsigned gid) { (void)gid; return unsupported(); }

/* Imported by std and crates but unavailable or unsupported on PS5. */
int fork(void) { return unsupported(); }
int chroot(const char *path) { (void)path; return unsupported(); }
int setsid(void) { return unsupported(); }
int symlink(const char *target, const char *path) { (void)target; (void)path; return unsupported(); }
int symlinkat(const char *target, int fd, const char *path) { (void)target; (void)fd; (void)path; return unsupported(); }
long readlink(const char *path, char *buf, size_t size) { (void)path; (void)buf; (void)size; return unsupported(); }
long readlinkat(int fd, const char *path, char *buf, size_t size) { (void)fd; (void)path; (void)buf; (void)size; return unsupported(); }
int mkstemp(char *template_) { (void)template_; return unsupported(); }
void *tmpfile(void) { *__error() = PS5_ENOSYS; return NULL; }
const char *gai_strerror(int code) { (void)code; return "name resolution error"; }
int setpgid(int pid, int pgid) { (void)pid; (void)pgid; return unsupported(); }
int link(const char *p1, const char *p2) { (void)p1; (void)p2; return unsupported(); }
int linkat(int fd1, const char *p1, int fd2, const char *p2, int flag) { (void)fd1; (void)p1; (void)fd2; (void)p2; (void)flag; return unsupported(); }
int fchdir(int fd) { (void)fd; return unsupported(); }
int chown(const char *path, unsigned uid, unsigned gid) { (void)path; (void)uid; (void)gid; return unsupported(); }
int lchown(const char *path, unsigned uid, unsigned gid) { (void)path; (void)uid; (void)gid; return unsupported(); }
int fchown(int fd, unsigned uid, unsigned gid) { (void)fd; (void)uid; (void)gid; return unsupported(); }
int fchownat(int fd, const char *path, unsigned uid, unsigned gid, int flag) { (void)fd; (void)path; (void)uid; (void)gid; (void)flag; return unsupported(); }
int posix_fadvise(int fd, long offset, long len, int advice) { (void)fd; (void)offset; (void)len; (void)advice; return 0; }
int procctl(int idtype, long id, int cmd, void *data) { (void)idtype; (void)id; (void)cmd; (void)data; return unsupported(); }
int sethostname(const char *name, int namelen) { (void)name; (void)namelen; return unsupported(); }
int setdomainname(const char *name, int namelen) { (void)name; (void)namelen; return unsupported(); }
int getloadavg(double loadavg[], int nelem)
{
    if (nelem < 0)
        return -1;
    int n = nelem > 3 ? 3 : nelem;
    for (int i = 0; i < n; i++)
        loadavg[i] = 0.0;
    return n;
}
int posix_spawn(void *pid, const char *path, const void *fa, const void *attrp, char *const argv[], char *const envp[]) {
    (void)pid; (void)path; (void)fa; (void)attrp; (void)argv; (void)envp; return PS5_ENOSYS;
}
int posix_spawnp(void *pid, const char *file, const void *fa, const void *attrp, char *const argv[], char *const envp[]) {
    (void)pid; (void)file; (void)fa; (void)attrp; (void)argv; (void)envp; return PS5_ENOSYS;
}

/*
 * std/libc built for FreeBSD 11 (the PS5's ABI) names stat@FBSD_1.0, kevent@FBSD_1.0, etc.;
 * ps5-link.sh binds those versioned names here.
 */
struct stat;
struct dirent;
struct kevent;
typedef struct _dirdesc DIR;
extern int stat(const char *path, struct stat *sb);
extern int lstat(const char *path, struct stat *sb);
extern int fstat(int fd, struct stat *sb);
extern int fstatat(int fd, const char *path, struct stat *sb, int flag);
extern struct dirent *readdir(DIR *dir);
extern int kevent(int kq, const struct kevent *changelist, int nchanges,
                  struct kevent *eventlist, int nevents, const struct ps5_timespec *timeout);

int rustudio_stat11(const char *path, struct stat *sb) { return stat(path, sb); }
int rustudio_lstat11(const char *path, struct stat *sb) { return lstat(path, sb); }
int rustudio_fstat11(int fd, struct stat *sb) { return fstat(fd, sb); }
int rustudio_fstatat11(int fd, const char *path, struct stat *sb, int flag) { return fstatat(fd, path, sb, flag); }
struct dirent *rustudio_readdir11(DIR *dir) { return readdir(dir); }
int rustudio_kevent11(int kq, const struct kevent *changelist, int nchanges,
                      struct kevent *eventlist, int nevents, const struct ps5_timespec *timeout) {
    return kevent(kq, changelist, nchanges, eventlist, nevents, timeout);
}
int rustudio_fstatfs11(int fd, void *buf) { (void)fd; (void)buf; return unsupported(); }
int rustudio_mknodat11(int fd, const char *path, unsigned mode, unsigned dev) {
    (void)fd; (void)path; (void)mode; (void)dev; return unsupported();
}

typedef void (*PFN_vkVoidFunction)(void);
extern PFN_vkVoidFunction vk_icdGetInstanceProcAddr(void *instance, const char *name);

PFN_vkVoidFunction vkGetInstanceProcAddr(void *instance, const char *name)
{
    return vk_icdGetInstanceProcAddr(instance, name);
}
