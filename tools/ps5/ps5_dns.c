/*
 * Real getaddrinfo / freeaddrinfo for Rustudio on PS5.
 *
 * PS5_Vulkan's libps5platform.a stubs getaddrinfo to always fail; ps5-link.sh
 * rebinds getaddrinfo/freeaddrinfo here so Rust std::net::ToSocketAddrs, ureq,
 * tungstenite, and tokio can resolve Roblox and CDN hostnames.
 *
 * Resolution order:
 *   1. Numeric IPv4, "localhost", or passive/NULL node.
 *   2. Thread-safe 64-entry TTL cache (60s).
 *   3. Native PS5 libSceNet (sceNetResolverStartNtoa), loaded dynamically so no
 *      static PRX import is added and the console's own DNS settings are used.
 *   4. Built-in RFC 1035 UDP DNS A-record client fallback (1.1.1.1, 8.8.8.8).
 */
#include <arpa/inet.h>
#include <ctype.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#ifdef __FreeBSD__
extern void rustudio_ps5_log(const char *text);
extern int sceKernelGetModuleList(int *handles, size_t count, size_t *actual);
extern int sceKernelGetModuleInfo(int handle, void *info);
extern int sceKernelLoadStartModule(const char *path, size_t argc, const void *argv,
                                    uint32_t flags, void *opt, int *result);
extern int sceKernelDlsym(int handle, const char *symbol, void **address);
#else
static void rustudio_ps5_log(const char *text) { fprintf(stderr, "%s\n", text); }
#endif

static void dns_log(const char *fmt, const char *host, const char *detail)
{
    char buf[512];
    snprintf(buf, sizeof(buf), fmt, host, detail);
    rustudio_ps5_log(buf);
}

static int parse_ipv4(const char *s, struct in_addr *out)
{
    if (s == NULL || *s == '\0')
        return 0;
    uint32_t parts[4];
    const char *p = s;
    for (int i = 0; i < 4; i++) {
        if (!isdigit((unsigned char)*p))
            return 0;
        unsigned long v = 0;
        int digits = 0;
        while (isdigit((unsigned char)*p)) {
            v = v * 10u + (unsigned long)(*p - '0');
            if (v > 255u || ++digits > 3)
                return 0;
            p++;
        }
        parts[i] = (uint32_t)v;
        if (i < 3) {
            if (*p != '.')
                return 0;
            p++;
        }
    }
    if (*p != '\0')
        return 0;
    out->s_addr = htonl((parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3]);
    return 1;
}

static void fmt_ipv4(struct in_addr a, char *buf, size_t cap)
{
    uint32_t h = ntohl(a.s_addr);
    snprintf(buf, cap, "%u.%u.%u.%u",
             (h >> 24) & 0xFFu, (h >> 16) & 0xFFu, (h >> 8) & 0xFFu, h & 0xFFu);
}

static int parse_service_port(const char *service, uint16_t *out_port)
{
    if (service == NULL || service[0] == '\0') {
        *out_port = 0;
        return 0;
    }
    if (strcmp(service, "http") == 0 || strcmp(service, "ws") == 0) {
        *out_port = 80;
        return 0;
    }
    if (strcmp(service, "https") == 0 || strcmp(service, "wss") == 0) {
        *out_port = 443;
        return 0;
    }
    char *end = NULL;
    unsigned long p = strtoul(service, &end, 10);
    if (end == service || *end != '\0' || p > 65535UL)
        return -1;
    *out_port = (uint16_t)p;
    return 0;
}

static void normalize_host(const char *in, char *out, size_t cap)
{
    size_t i = 0;
    for (; in[i] != '\0' && i + 1 < cap; i++)
        out[i] = (char)tolower((unsigned char)in[i]);
    while (i > 0 && out[i - 1] == '.')
        i--;
    out[i] = '\0';
}

/* ---------------- 64-entry TTL cache ---------------- */

#define DNS_CACHE_CAP 64
#define DNS_MAX_IPS 8
#define DNS_TTL_SECS 60

struct dns_cache_entry {
    char host[256];
    struct in_addr ips[DNS_MAX_IPS];
    int count;
    time_t expires;
};

static pthread_mutex_t g_dns_lock = PTHREAD_MUTEX_INITIALIZER;
static struct dns_cache_entry g_dns_cache[DNS_CACHE_CAP];
static int g_dns_cache_next = 0;

static int cache_lookup(const char *host, struct in_addr out[DNS_MAX_IPS])
{
    time_t now = time(NULL);
    int found = 0;
    pthread_mutex_lock(&g_dns_lock);
    for (int i = 0; i < DNS_CACHE_CAP; i++) {
        if (g_dns_cache[i].count > 0 && g_dns_cache[i].expires > now &&
            strcmp(g_dns_cache[i].host, host) == 0) {
            found = g_dns_cache[i].count;
            memcpy(out, g_dns_cache[i].ips, (size_t)found * sizeof(struct in_addr));
            break;
        }
    }
    pthread_mutex_unlock(&g_dns_lock);
    return found;
}

static void cache_store(const char *host, const struct in_addr *ips, int count)
{
    if (count <= 0 || strlen(host) >= sizeof(g_dns_cache[0].host))
        return;
    if (count > DNS_MAX_IPS)
        count = DNS_MAX_IPS;
    time_t exp = time(NULL) + DNS_TTL_SECS;
    pthread_mutex_lock(&g_dns_lock);
    int slot = -1;
    for (int i = 0; i < DNS_CACHE_CAP; i++) {
        if (g_dns_cache[i].count > 0 && strcmp(g_dns_cache[i].host, host) == 0) {
            slot = i;
            break;
        }
    }
    if (slot < 0) {
        slot = g_dns_cache_next;
        g_dns_cache_next = (g_dns_cache_next + 1) % DNS_CACHE_CAP;
    }
    snprintf(g_dns_cache[slot].host, sizeof(g_dns_cache[slot].host), "%s", host);
    memcpy(g_dns_cache[slot].ips, ips, (size_t)count * sizeof(struct in_addr));
    g_dns_cache[slot].count = count;
    g_dns_cache[slot].expires = exp;
    pthread_mutex_unlock(&g_dns_lock);
}

/* ---------------- Tier 1: PS5 libSceNet resolver ---------------- */

#ifdef __FreeBSD__
typedef int (*fn_sceNetInit)(void);
typedef int (*fn_sceNetPoolCreate)(const char *, int, int);
typedef int (*fn_sceNetResolverCreate)(const char *, int, int);
typedef int (*fn_sceNetResolverStartNtoa)(int, const char *, struct in_addr *, int, int, int);
typedef int (*fn_sceNetResolverDestroy)(int);

static pthread_mutex_t g_scenet_lock = PTHREAD_MUTEX_INITIALIZER;
static int g_scenet_state = 0; /* 0 = uninit, 1 = ready, -1 = unavailable */
static int g_scenet_pool = -1;
static fn_sceNetResolverCreate p_sceNetResolverCreate = NULL;
static fn_sceNetResolverStartNtoa p_sceNetResolverStartNtoa = NULL;
static fn_sceNetResolverDestroy p_sceNetResolverDestroy = NULL;

static int find_scenet_module(void)
{
    int handles[512];
    size_t count = 0;
    if (sceKernelGetModuleList(handles, sizeof(handles) / sizeof(handles[0]), &count) == 0) {
        static const uint64_t sizes[] = { 0x160, 0x168, 0x1a0, 0x1a8 };
        for (size_t i = 0; i < count; i++) {
            for (size_t k = 0; k < sizeof(sizes) / sizeof(sizes[0]); k++) {
                struct { uint64_t size; char name[256]; uint8_t rest[0x400]; } info;
                memset(&info, 0, sizeof(info));
                info.size = sizes[k];
                if (sceKernelGetModuleInfo(handles[i], &info) != 0)
                    continue;
                if (strstr(info.name, "libSceNet.sprx") != NULL ||
                    strcmp(info.name, "libSceNet") == 0)
                    return handles[i];
                break;
            }
        }
    }
    return sceKernelLoadStartModule("/system/common/lib/libSceNet.sprx", 0, NULL, 0, NULL, NULL);
}

static int ensure_scenet(void)
{
    pthread_mutex_lock(&g_scenet_lock);
    if (g_scenet_state != 0) {
        int st = g_scenet_state;
        pthread_mutex_unlock(&g_scenet_lock);
        return st == 1 ? 0 : -1;
    }

    int h = find_scenet_module();
    if (h < 0) {
        g_scenet_state = -1;
        pthread_mutex_unlock(&g_scenet_lock);
        return -1;
    }

    void *s_init = NULL, *s_pool = NULL, *s_rcreate = NULL, *s_rntoa = NULL, *s_rdestroy = NULL;
    if (sceKernelDlsym(h, "sceNetInit", &s_init) != 0 ||
        sceKernelDlsym(h, "sceNetPoolCreate", &s_pool) != 0 ||
        sceKernelDlsym(h, "sceNetResolverCreate", &s_rcreate) != 0 ||
        sceKernelDlsym(h, "sceNetResolverStartNtoa", &s_rntoa) != 0 ||
        sceKernelDlsym(h, "sceNetResolverDestroy", &s_rdestroy) != 0) {
        g_scenet_state = -1;
        pthread_mutex_unlock(&g_scenet_lock);
        return -1;
    }

    fn_sceNetInit p_init = (fn_sceNetInit)s_init;
    fn_sceNetPoolCreate p_pool = (fn_sceNetPoolCreate)s_pool;
    (void)p_init(); /* May return already-initialized; pool creation validates usability */

    int pool = p_pool("rustudio_dns", 16 * 1024, 0);
    if (pool < 0) {
        g_scenet_state = -1;
        pthread_mutex_unlock(&g_scenet_lock);
        return -1;
    }

    g_scenet_pool = pool;
    p_sceNetResolverCreate = (fn_sceNetResolverCreate)s_rcreate;
    p_sceNetResolverStartNtoa = (fn_sceNetResolverStartNtoa)s_rntoa;
    p_sceNetResolverDestroy = (fn_sceNetResolverDestroy)s_rdestroy;
    g_scenet_state = 1;
    pthread_mutex_unlock(&g_scenet_lock);
    return 0;
}

static int resolve_via_scenet(const char *host, struct in_addr out[DNS_MAX_IPS])
{
    if (ensure_scenet() != 0)
        return 0;
    int rid = p_sceNetResolverCreate("rustudio_q", g_scenet_pool, 0);
    if (rid < 0)
        return 0;
    struct in_addr addr;
    memset(&addr, 0, sizeof(addr));
    int rc = p_sceNetResolverStartNtoa(rid, host, &addr, 3000000, 2, 0);
    p_sceNetResolverDestroy(rid);
    if (rc == 0 && addr.s_addr != 0) {
        out[0] = addr;
        return 1;
    }
    return 0;
}
#else
static int resolve_via_scenet(const char *host, struct in_addr out[DNS_MAX_IPS])
{
    (void)host;
    (void)out;
    return 0;
}
#endif

/* ---------------- Tier 2: RFC 1035 UDP DNS fallback ---------------- */

static int dns_encode_qname(const char *host, uint8_t *buf, size_t cap)
{
    size_t pos = 0;
    const char *p = host;
    while (*p != '\0') {
        const char *dot = strchr(p, '.');
        size_t len = dot ? (size_t)(dot - p) : strlen(p);
        if (len == 0 || len > 63 || pos + 1 + len >= cap)
            return -1;
        buf[pos++] = (uint8_t)len;
        memcpy(buf + pos, p, len);
        pos += len;
        if (!dot)
            break;
        p = dot + 1;
    }
    if (pos + 1 > cap)
        return -1;
    buf[pos++] = 0;
    return (int)pos;
}

static int dns_skip_name(const uint8_t *pkt, size_t len, size_t pos)
{
    int jumps = 0;
    while (pos < len) {
        uint8_t c = pkt[pos];
        if (c == 0)
            return (int)(pos + 1);
        if ((c & 0xC0u) == 0xC0u) {
            if (pos + 2 > len)
                return -1;
            return (int)(pos + 2);
        }
        if ((c & 0xC0u) != 0 || ++jumps > 128)
            return -1;
        pos += 1u + (size_t)c;
    }
    return -1;
}

static int query_udp_dns_server(const char *server_ip, const char *host, struct in_addr out[DNS_MAX_IPS])
{
    uint8_t req[512];
    static uint16_t txid_seq = 0x4210;
    uint16_t txid = __atomic_add_fetch(&txid_seq, 1, __ATOMIC_RELAXED);

    memset(req, 0, 12);
    req[0] = (uint8_t)(txid >> 8);
    req[1] = (uint8_t)(txid & 0xFF);
    req[2] = 0x01; /* RD = 1 */
    req[5] = 0x01; /* QDCOUNT = 1 */

    int qlen = dns_encode_qname(host, req + 12, sizeof(req) - 16);
    if (qlen < 0)
        return 0;
    size_t req_len = 12u + (size_t)qlen;
    req[req_len++] = 0x00;
    req[req_len++] = 0x01; /* QTYPE = A */
    req[req_len++] = 0x00;
    req[req_len++] = 0x01; /* QCLASS = IN */

    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0)
        return 0;

    struct sockaddr_in dst;
    memset(&dst, 0, sizeof(dst));
#ifdef __FreeBSD__
    dst.sin_len = sizeof(dst);
#endif
    dst.sin_family = AF_INET;
    dst.sin_port = htons(53);
    if (!parse_ipv4(server_ip, &dst.sin_addr)) {
        close(fd);
        return 0;
    }

    int count = 0;
    if (sendto(fd, req, req_len, 0, (struct sockaddr *)&dst, sizeof(dst)) == (ssize_t)req_len) {
        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = POLLIN;
        pfd.revents = 0;
        if (poll(&pfd, 1, 2000) > 0 && (pfd.revents & POLLIN)) {
            uint8_t resp[1500];
            ssize_t n = recvfrom(fd, resp, sizeof(resp), 0, NULL, NULL);
            if (n >= 12 &&
                resp[0] == (uint8_t)(txid >> 8) &&
                resp[1] == (uint8_t)(txid & 0xFF) &&
                (resp[2] & 0x80u) != 0 &&
                (resp[3] & 0x0Fu) == 0) {
                uint16_t qdcount = (uint16_t)((resp[4] << 8) | resp[5]);
                uint16_t ancount = (uint16_t)((resp[6] << 8) | resp[7]);
                size_t pos = 12;
                int ok = 1;
                for (uint16_t i = 0; i < qdcount; i++) {
                    int next = dns_skip_name(resp, (size_t)n, pos);
                    if (next < 0 || (size_t)next + 4u > (size_t)n) {
                        ok = 0;
                        break;
                    }
                    pos = (size_t)next + 4u;
                }
                for (uint16_t i = 0; ok && i < ancount && count < DNS_MAX_IPS; i++) {
                    int next = dns_skip_name(resp, (size_t)n, pos);
                    if (next < 0 || (size_t)next + 10u > (size_t)n)
                        break;
                    pos = (size_t)next;
                    uint16_t rtype = (uint16_t)((resp[pos] << 8) | resp[pos + 1]);
                    uint16_t rclass = (uint16_t)((resp[pos + 2] << 8) | resp[pos + 3]);
                    uint16_t rdlen = (uint16_t)((resp[pos + 8] << 8) | resp[pos + 9]);
                    pos += 10u;
                    if (pos + rdlen > (size_t)n)
                        break;
                    if (rtype == 1 && rclass == 1 && rdlen == 4) {
                        memcpy(&out[count].s_addr, resp + pos, 4);
                        count++;
                    }
                    pos += rdlen;
                }
            }
        }
    }

    close(fd);
    return count;
}

static int resolve_via_udp(const char *host, struct in_addr out[DNS_MAX_IPS])
{
    static const char *const servers[] = { "1.1.1.1", "8.8.8.8" };
    for (size_t i = 0; i < sizeof(servers) / sizeof(servers[0]); i++) {
        int n = query_udp_dns_server(servers[i], host, out);
        if (n > 0)
            return n;
    }
    return 0;
}

/* ---------------- Public getaddrinfo / freeaddrinfo ---------------- */

static struct addrinfo *make_ai_v4(struct in_addr addr, uint16_t port, int socktype, int protocol)
{
    struct addrinfo *ai = (struct addrinfo *)calloc(1, sizeof(struct addrinfo));
    struct sockaddr_in *sa = (struct sockaddr_in *)calloc(1, sizeof(struct sockaddr_in));
    if (ai == NULL || sa == NULL) {
        free(ai);
        free(sa);
        return NULL;
    }
#ifdef __FreeBSD__
    sa->sin_len = sizeof(struct sockaddr_in);
#endif
    sa->sin_family = AF_INET;
    sa->sin_port = htons(port);
    sa->sin_addr = addr;

    ai->ai_family = AF_INET;
    ai->ai_socktype = socktype;
    ai->ai_protocol = protocol;
    ai->ai_addrlen = sizeof(struct sockaddr_in);
    ai->ai_canonname = NULL;
    ai->ai_addr = (struct sockaddr *)sa;
    ai->ai_next = NULL;
    return ai;
}

void rustudio_freeaddrinfo(struct addrinfo *info)
{
    while (info != NULL) {
        struct addrinfo *next = info->ai_next;
        free(info->ai_addr);
        free(info->ai_canonname);
        free(info);
        info = next;
    }
}

int rustudio_getaddrinfo(const char *node, const char *service,
                         const struct addrinfo *hints, struct addrinfo **result)
{
    if (result == NULL)
        return EAI_FAIL;
    *result = NULL;

    if (node == NULL && service == NULL)
        return EAI_NONAME;

    int family = hints ? hints->ai_family : AF_UNSPEC;
    if (family != AF_UNSPEC && family != AF_INET)
        return EAI_FAMILY;

    int socktype = hints ? hints->ai_socktype : 0;
    int protocol = hints ? hints->ai_protocol : 0;
    int flags = hints ? hints->ai_flags : 0;
    if (socktype == 0)
        socktype = SOCK_STREAM;
    if (protocol == 0)
        protocol = (socktype == SOCK_DGRAM) ? IPPROTO_UDP : IPPROTO_TCP;

    uint16_t port = 0;
    if (parse_service_port(service, &port) != 0)
        return EAI_SERVICE;

    struct in_addr ips[DNS_MAX_IPS];
    int count = 0;

    if (node == NULL || node[0] == '\0') {
        ips[0].s_addr = (flags & AI_PASSIVE) ? htonl(INADDR_ANY) : htonl(INADDR_LOOPBACK);
        count = 1;
    } else if (parse_ipv4(node, &ips[0])) {
        count = 1;
    } else if (flags & AI_NUMERICHOST) {
        return EAI_NONAME;
    } else {
        char host[256];
        normalize_host(node, host, sizeof(host));
        if (strcmp(host, "localhost") == 0) {
            ips[0].s_addr = htonl(INADDR_LOOPBACK);
            count = 1;
        } else {
            count = cache_lookup(host, ips);
            if (count == 0) {
                const char *via = "sceNet";
                count = resolve_via_scenet(host, ips);
                if (count == 0) {
                    via = "udp";
                    count = resolve_via_udp(host, ips);
                }
                if (count > 0) {
                    cache_store(host, ips, count);
                    char ipbuf[32];
                    char detail[96];
                    fmt_ipv4(ips[0], ipbuf, sizeof(ipbuf));
                    snprintf(detail, sizeof(detail), "%s (n=%d, via %s)", ipbuf, count, via);
                    dns_log("[dns] %s -> %s", host, detail);
                } else {
                    dns_log("[dns] %s -> FAILED (%s)", host, "no A record");
                    return EAI_NONAME;
                }
            }
        }
    }

    struct addrinfo *head = NULL;
    struct addrinfo *tail = NULL;
    for (int i = 0; i < count; i++) {
        struct addrinfo *item = make_ai_v4(ips[i], port, socktype, protocol);
        if (item == NULL) {
            rustudio_freeaddrinfo(head);
            return EAI_MEMORY;
        }
        if (head == NULL)
            head = item;
        else
            tail->ai_next = item;
        tail = item;
    }

    *result = head;
    return 0;
}
