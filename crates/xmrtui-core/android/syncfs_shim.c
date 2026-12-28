#include <sys/syscall.h>
#include <unistd.h>

/* Bionic exports syncfs() only from API 29. The kernel syscall has existed
   since Linux 3.0, so provide the wrapper for API-24 builds. */
int syncfs(int fd) {
    return (int)syscall(__NR_syncfs, fd);
}
