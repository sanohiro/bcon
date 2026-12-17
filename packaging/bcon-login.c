/*
 * Root-only RPM entry point for the SELinux transition to local_login_t.
 * The transition runs this program with secure execution enabled. Start
 * the distribution's login in the same domain with a fresh environment
 * so pam_systemd can read the verified primary VT via secure_getenv().
 * No account selection, authentication or shell execution happens here.
 */
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv, char **envp)
{
    if (argc != 2 || getuid() != 0 || geteuid() != 0 || !isatty(STDIN_FILENO))
        return 1;

    const char *vt = argv[1];
    if (vt[0] < '1' || vt[0] > '9' || strlen(vt) > 2 ||
        (vt[1] && (vt[1] < '0' || vt[1] > '9' || strcmp(vt, "63") > 0)))
        return 1;

    /* Do not forward arbitrary environment names across the second exec.
     * In particular, keep loader settings, PAM metadata and paths out. */
    static const char *const allowed[] = {
        "TERM=", "LANG=", "LANGUAGE=", "LC_ALL=", "LC_CTYPE=", "LC_NUMERIC=",
        "LC_TIME=", "LC_COLLATE=", "LC_MONETARY=", "LC_MESSAGES=", "LC_PAPER=",
        "LC_NAME=", "LC_ADDRESS=", "LC_TELEPHONE=", "LC_MEASUREMENT=",
        "LC_IDENTIFICATION=",
    };
    char number[sizeof("XDG_VTNR=63")];
    snprintf(number, sizeof(number), "XDG_VTNR=%s", vt);
    char *clean[5 + sizeof(allowed) / sizeof(allowed[0])] = {
        "XDG_SEAT=seat0", number, "TERM_PROGRAM=bcon", "COLORTERM=truecolor",
    };
    size_t n = 4;
    for (size_t i = 0; i < sizeof(allowed) / sizeof(allowed[0]); ++i) {
        for (char **e = envp; *e; ++e) {
            if (strncmp(*e, allowed[i], strlen(allowed[i])) == 0) {
                clean[n++] = *e;
                break;
            }
        }
    }

    char *args[] = {"login", "-p", NULL};
    execve("/bin/login", args, clean);
    perror("/bin/login");
    return 1;
}
