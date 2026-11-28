/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/* Check guest randomness, clocks, counters, identity, and mappings. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/auxv.h>
#include <sys/mman.h>
#include <sys/random.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#ifdef PROBE_PADDING
static const unsigned char image_padding[131072] __attribute__((used)) = {1};
#endif

static sigjmp_buf unavailable;
static volatile sig_atomic_t probing;
enum { FUTEX_WAIT_PRIVATE = 128 };

static void counter_signal(int signal)
{
    if (probing) siglongjmp(unavailable, 1);
    _exit(128 + signal);
}

static uint64_t counter(void)
{
    uint64_t value;
    asm volatile("isb; mrs %0, cntvct_el0" : "=r"(value) :: "memory");
    return value;
}

static size_t read_file(const char *name, unsigned char *bytes, size_t size)
{
    int fd = open(name, O_RDONLY);
    size_t done = 0;
    if (fd < 0) { perror(name); exit(2); }
    while (done < size) {
        ssize_t count = read(fd, bytes + done, size - done);
        if (count < 0 && errno == EINTR) continue;
        if (count < 0) { perror(name); exit(2); }
        if (!count) break;
        done += (size_t)count;
    }
    close(fd);
    return done;
}

static void print_bytes(const char *name, const unsigned char *bytes, size_t size)
{
    printf("%s ", name);
    for (size_t i = 0; i < size; i++) printf("%02x", bytes[i]);
    putchar('\n');
}

static int probe(int argc, char **argv)
{
    unsigned char startup[16], syscall_bytes[64], device_bytes[64], boot_id[64];
    unsigned char contract[8] = {0};
    struct timespec real, monotonic;
    uint64_t frequency, ticks_start, ticks_end;
    volatile uint64_t pmu = 0;
    volatile int pmu_available = 0;
    void *mapping;
    long pid, tid;
    size_t boot_id_size;
    unsigned long loops = argc > 1 ? strtoul(argv[1], NULL, 10) : 10000;
    if (read_file("/proc/sys/kernel/random/noctum_deterministic", contract, sizeof(contract)) != 2
        || contract[0] != '1') return 3;
    memcpy(startup, (void *)getauxval(AT_RANDOM), sizeof(startup));
    signal(SIGILL, counter_signal);
    asm volatile(".inst 0xd289c63f" ::: "memory");
    if (getrandom(syscall_bytes, sizeof(syscall_bytes), 0) != (ssize_t)sizeof(syscall_bytes)) return 4;
    if (read_file("/dev/urandom", device_bytes, sizeof(device_bytes)) != sizeof(device_bytes)) return 5;
    boot_id_size = read_file("/proc/sys/kernel/random/boot_id", boot_id, sizeof(boot_id));
    if (clock_gettime(CLOCK_REALTIME, &real) || clock_gettime(CLOCK_MONOTONIC, &monotonic)) return 6;
    pid = getpid();
    tid = syscall(SYS_gettid);
    mapping = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (mapping == MAP_FAILED) return 7;
    *(volatile unsigned char *)mapping = 42;
    asm volatile("mrs %0, cntfrq_el0" : "=r"(frequency));
    ticks_start = counter();
    for (unsigned long i = 0; i < loops; i++) asm volatile("nop" ::: "memory");
    ticks_end = counter();
    if (!sigsetjmp(unavailable, 1)) {
        probing = 1;
        asm volatile("mrs %0, pmccntr_el0" : "=r"(pmu));
        probing = 0;
        pmu_available = 1;
    } else {
        probing = 0;
    }
    asm volatile(".inst 0xd289c65f" ::: "memory");
    print_bytes("startup", startup, sizeof(startup));
    print_bytes("getrandom", syscall_bytes, sizeof(syscall_bytes));
    print_bytes("urandom", device_bytes, sizeof(device_bytes));
    print_bytes("boot_id", boot_id, boot_id_size);
    printf("realtime %jd %ld\nmonotonic %jd %ld\n", (intmax_t)real.tv_sec, real.tv_nsec,
           (intmax_t)monotonic.tv_sec, monotonic.tv_nsec);
    printf("identity %ld %ld\nmapping %p\n", pid, tid, mapping);
    printf("counter %" PRIu64 " %" PRIu64 " %" PRIu64 "\n", frequency, ticks_start, ticks_end);
    printf("pmu %d %" PRIu64 "\n", pmu_available, pmu);
    munmap(mapping, 4096);
    return 0;
}

struct arguments {
    int argc;
    char **argv;
    int result;
};

static void *run_probe(void *value)
{
    struct arguments *arguments = value;
    arguments->result = probe(arguments->argc, arguments->argv);
    return NULL;
}

int main(int argc, char **argv)
{
    int word = 1;
    pthread_t thread;
    struct arguments arguments = {argc, argv, 0};

    /* FUTEX_WAIT_PRIVATE must reject an unequal word with EAGAIN. */
    errno = 0;
    if (syscall(SYS_futex, &word, FUTEX_WAIT_PRIVATE, 0, NULL, NULL, 0) != -1 || errno != EAGAIN) {
        fputs("The kernel does not support futex waits.\n", stderr);
        return 8;
    }
    if (pthread_create(&thread, NULL, run_probe, &arguments)) return 9;
    if (pthread_join(thread, NULL)) return 10;
    return arguments.result;
}
