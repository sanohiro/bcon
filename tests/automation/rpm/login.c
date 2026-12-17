/* Test the RPM login entry point without executing login or needing root. */
#include <assert.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int login_entry(int, char **, char **);

static uid_t uid;
static int tty = 1;
static const char *expected_vt;

uid_t __wrap_getuid(void) { return uid; }
uid_t __wrap_geteuid(void) { return uid; }
int __wrap_isatty(int fd) { return tty && fd == STDIN_FILENO; }

int __wrap_execve(const char *path, char *const args[], char *const env[])
{
    assert(expected_vt);
    assert(!strcmp(path, "/bin/login"));
    assert(!strcmp(args[0], "login") && !strcmp(args[1], "-p") && !args[2]);
    assert(!strcmp(env[0], "XDG_SEAT=seat0") && !strcmp(env[1], expected_vt));
    assert(!strcmp(env[2], "TERM_PROGRAM=bcon") && !strcmp(env[3], "COLORTERM=truecolor"));
    assert(!strcmp(env[4], "TERM=linux") && !strcmp(env[5], "LANG=ja_JP.UTF-8"));
    assert(!strcmp(env[6], "LC_TIME=C") && !env[7]);
    // Simulate a successful exec without returning to the entry point.
    exit(0);
}

int main(void)
{
    char *env[] = {"XDG_SEAT=seat1", "XDG_VTNR=5", "XDG_SESSION_ID=1", "PATH=/tmp",
                   "TERM=linux", "TERM=duplicate", "LANG=ja_JP.UTF-8", "LC_TIME=C",
                   "LC_UNKNOWN=ignored", "TERM_PROGRAM=other", "SHELL=/bin/sh", NULL};
    char *args[] = {"bcon-login", "2", NULL};
    assert(login_entry(1, args, env) != 0);
    assert(login_entry(3, args, env) != 0);
    uid = 1000;
    assert(login_entry(2, args, env) != 0);
    uid = 0;
    tty = 0;
    assert(login_entry(2, args, env) != 0);
    tty = 1;
    char *invalid[] = {"", "0", "02", "+2", "-f", "2 ", "64", "100", NULL};
    for (int i = 0; invalid[i]; ++i) {
        args[1] = invalid[i];
        assert(login_entry(2, args, env) != 0);
    }
    args[1] = "63";
    expected_vt = "XDG_VTNR=63";
    login_entry(2, args, env);
    return 1;
}
