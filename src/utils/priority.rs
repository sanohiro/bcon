//! Keep input and drawing prompt while other programs use every CPU.

/// Give the calling thread the lowest real-time priority, as sway and KWin
/// do. Threads and programs it starts return to normal scheduling. Without
/// the privilege, bcon keeps running at normal priority.
pub(crate) fn raise_thread(name: &str) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: the parameter outlives the call. Linux applies pid 0 to
        // the calling thread only.
        let result = unsafe {
            let param = libc::sched_param { sched_priority: libc::sched_get_priority_min(libc::SCHED_RR) };
            libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &param)
        };
        if result == 0 {
            log::info!("Real-time scheduling for the {name} thread");
        } else {
            log::debug!("Normal scheduling for the {name} thread: {}", std::io::Error::last_os_error());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn raised_threads_do_not_pass_their_priority_on() {
    let policy = || unsafe { libc::sched_getscheduler(0) };
    std::thread::spawn(move || {
        raise_thread("test");
        // Containers and ordinary users may not be allowed to raise it.
        if policy() != libc::SCHED_RR | libc::SCHED_RESET_ON_FORK { return; }
        assert_eq!(std::thread::spawn(policy).join().unwrap(), libc::SCHED_OTHER);
        let child = std::process::Command::new("sh").args(["-c", "cat /proc/self/stat"]).output().unwrap();
        let stat = String::from_utf8(child.stdout).unwrap();
        // Fields after the parenthesized name start at 3. Policy is 41.
        assert_eq!(stat.rsplit(')').next().unwrap().split_whitespace().nth(38), Some("0"));
    }).join().unwrap();
}
