/* LD_PRELOAD shim for scripts/ort-no-network.sh (FAT-5).
 * Logs every socket(), connect() and name lookup (getaddrinfo,
 * gethostbyname, gethostbyname2, gethostbyname_r) to $NETSHIM_LOG, one
 * line each, then calls the real function. It also logs each dlopen() of
 * an onnxruntime library, so the proof can show ONNX Runtime was loaded.
 * It blocks nothing: the check runs under unshare -rn and fails on any
 * logged network line.
 * Built by the check with: cc -shared -fPIC -o netshim.so netshim.c -ldl
 * An LD_PRELOAD shim sees calls through libc only; a raw syscall would
 * not show here. The unshare -rn namespace still has no route out. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <netdb.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static void note(const char *fmt, ...) {
  const char *path = getenv("NETSHIM_LOG");
  if (!path) return;
  char cmd[160] = {0};
  int c = open("/proc/self/cmdline", O_RDONLY | O_CLOEXEC);
  if (c >= 0) {
    ssize_t n = read(c, cmd, sizeof cmd - 1);
    for (ssize_t i = 0; i < n; i++) if (!cmd[i] || cmd[i] == '\n') cmd[i] = ' ';
    close(c);
  }
  char msg[512];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(msg, sizeof msg, fmt, ap);
  va_end(ap);
  struct timespec now;
  clock_gettime(CLOCK_MONOTONIC, &now);
  char line[768];
  int len = snprintf(line, sizeof line, "pid=%d %s t=%ld.%03ld cmd=[%s]\n", (int)getpid(), msg,
                     (long)now.tv_sec, now.tv_nsec / 1000000L, cmd);
  if (len < 0) return;
  if ((size_t)len >= sizeof line) len = sizeof line - 1;
  int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
  if (fd < 0) return;
  ssize_t w = write(fd, line, (size_t)len);
  (void)w;
  close(fd);
}

typedef int (*socket_fn)(int, int, int);
typedef int (*connect_fn)(int, const struct sockaddr *, socklen_t);
typedef int (*getaddrinfo_fn)(const char *, const char *, const struct addrinfo *,
                              struct addrinfo **);
typedef struct hostent *(*gethostbyname_fn)(const char *);
typedef struct hostent *(*gethostbyname2_fn)(const char *, int);
typedef int (*gethostbyname_r_fn)(const char *, struct hostent *, char *, size_t,
                                  struct hostent **, int *);
typedef void *(*dlopen_fn)(const char *, int);

/* The next definition of NAME, looked up per call (no shared state). */
#define REAL(name) ((name##_fn)dlsym(RTLD_NEXT, #name))

int socket(int domain, int type, int protocol) {
  if (domain == AF_UNIX) {
    note("unix_socket domain=%d type=%d", domain, type);
  } else {
    note("socket domain=%d type=%d", domain, type);
  }
  return REAL(socket)(domain, type, protocol);
}

int connect(int fd, const struct sockaddr *addr, socklen_t len) {
  int family = (addr && len >= (socklen_t)sizeof(addr->sa_family)) ? addr->sa_family : -1;
  if (family == AF_UNIX) {
    note("unix_connect family=%d", family);
  } else {
    note("connect family=%d", family);
  }
  return REAL(connect)(fd, addr, len);
}

int getaddrinfo(const char *node, const char *service, const struct addrinfo *hints,
                struct addrinfo **res) {
  note("getaddrinfo host=%s service=%s", node ? node : "(null)", service ? service : "(null)");
  return REAL(getaddrinfo)(node, service, hints, res);
}

struct hostent *gethostbyname(const char *name) {
  note("gethostbyname host=%s", name ? name : "(null)");
  return REAL(gethostbyname)(name);
}

struct hostent *gethostbyname2(const char *name, int af) {
  note("gethostbyname2 host=%s", name ? name : "(null)");
  return REAL(gethostbyname2)(name, af);
}

int gethostbyname_r(const char *name, struct hostent *ret, char *buf, size_t buflen,
                    struct hostent **result, int *h_errnop) {
  note("gethostbyname_r host=%s", name ? name : "(null)");
  return REAL(gethostbyname_r)(name, ret, buf, buflen, result, h_errnop);
}

void *dlopen(const char *file, int mode) {
  if (file && strstr(file, "onnxruntime")) note("load %s", file);
  return REAL(dlopen)(file, mode);
}
