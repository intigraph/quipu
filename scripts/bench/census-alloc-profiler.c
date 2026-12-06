/* Linux/glibc disposable-test profiler; never linked into Quipu. Arming:
 * agent-invoked via LD_PRELOAD on the owned benchmark executable only.
 * Marker opens enable/disable counters on that thread; marker I/O is outside
 * the copy timer. Counts requested allocation traffic, not retained heap. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <errno.h>
#include <limits.h>

extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void __libc_free(void *);
extern void *__libc_memalign(size_t, size_t);
static char begin_path[PATH_MAX], end_path[PATH_MAX];
static int log_fd = -1;
static _Thread_local int active;
static _Thread_local uint64_t calls, requested, sequence;

__attribute__((constructor)) static void prepare(void) {
    const char *root = getenv("QUIPU_ALLOC_ROOT");
    if (!root || strlen(root) > PATH_MAX - 32) return;
    snprintf(begin_path, sizeof(begin_path), "%s/alloc-start", root);
    snprintf(end_path, sizeof(end_path), "%s/alloc-stop", root);
    char path[PATH_MAX];
    snprintf(path, sizeof(path), "%s/allocations.jsonl", root);
    log_fd = (int)syscall(SYS_openat, AT_FDCWD, path, O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC, 0600);
}
static void charge(size_t size, void *result) {
    if (active && result) {calls++; requested += size;}
}
void *malloc(size_t n) {void *p=__libc_malloc(n);charge(n,p);return p;}
void *calloc(size_t n, size_t s) {void *p=__libc_calloc(n,s);if (!s || n<=SIZE_MAX/s) charge(n*s,p);return p;}
void *realloc(void *old, size_t n) {void *p=__libc_realloc(old,n);charge(n,p);return p;}
void free(void *p) {__libc_free(p);}
void *aligned_alloc(size_t alignment,size_t n) {void *p=__libc_memalign(alignment,n);charge(n,p);return p;}
int posix_memalign(void **result,size_t alignment,size_t n) {
    if (alignment<sizeof(void*) || (alignment&(alignment-1))) return EINVAL;
    void *p=__libc_memalign(alignment,n);if (!p) return ENOMEM;
    *result=p;charge(n,p);return 0;
}
static int marker_open(const char *path,int flags,mode_t mode) {
    if (log_fd>=0 && strcmp(path,end_path)==0) {
        active=0;
        char row[256];int length=snprintf(row,sizeof(row),
            "{\"allocation_sequence\":%llu,\"calls\":%llu,\"requested_bytes\":%llu}\n",
            (unsigned long long)sequence++, (unsigned long long)calls,(unsigned long long)requested);
        if (syscall(SYS_write,log_fd,row,(size_t)length)!=length) _exit(121);
    }
    int result=(int)syscall(SYS_openat,AT_FDCWD,path,flags,mode);
    if (log_fd>=0 && result>=0 && strcmp(path,begin_path)==0) {calls=0;requested=0;active=1;}
    return result;
}
int open(const char *path,int flags,...) {
    mode_t mode=0;if (flags&O_CREAT) {va_list ap;va_start(ap,flags);mode=(mode_t)va_arg(ap,int);va_end(ap);}
    return marker_open(path,flags,mode);
}
int open64(const char *path,int flags,...) {
    mode_t mode=0;if (flags&O_CREAT) {va_list ap;va_start(ap,flags);mode=(mode_t)va_arg(ap,int);va_end(ap);}
    return marker_open(path,flags,mode);
}
