// Stamp the worker's existing launch.ns clock just before exec. The PID
// survives exec, so /proc accounts for this small launcher too.
#include <stdio.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2)
        return 1;
    FILE *stamp = fopen("launch.ns", "w");
    if (!stamp || printf("%ld\n", (long)getpid()) < 0 || fflush(stdout))
        return 1;
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) ||
        fprintf(stamp, "%lld\n", (long long)ts.tv_sec * 1000000000 + ts.tv_nsec) < 0 ||
        fclose(stamp))
        return 1;
    execv(argv[1], argv + 1);
    perror("execv");
    return 1;
}
