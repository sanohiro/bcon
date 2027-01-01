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

/// Keep the code and data of a running terminal in memory. A build that
/// needs all of it would otherwise push them out to disk, and the next key
/// waits until they are read back. Mappings made later, such as those for a
/// long history, can still be swapped. Without the privilege, or if the
/// limit is too low, nothing changes.
pub(crate) fn keep_in_memory() {
    #[cfg(target_os = "linux")]
    lock_pages(&mut LOCKED.lock().unwrap_or_else(|e| e.into_inner()));
}

#[cfg(target_os = "linux")]
fn lock_pages(locked: &mut bool) {
    let start = std::time::Instant::now();
    // SAFETY: changes only how the kernel reclaims this process.
    *locked = unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_ONFAULT) } == 0;
    if *locked {
        log::info!("Keeping the terminal in memory ({:?})", start.elapsed());
    } else {
        log::debug!("Memory is not locked: {}", std::io::Error::last_os_error());
    }
}

#[cfg(target_os = "linux")]
static LOCKED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Return freed heap pages to the system. Locked pages do not go back.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) fn trim_heap() {
    // A second trim must not find the pages unlocked and leave them so.
    let mut locked = LOCKED.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: glibc owns the allocator and synchronizes its arenas.
    // Unlocking changes only how the kernel reclaims this process.
    unsafe {
        if *locked { libc::munlockall(); }
        libc::malloc_trim(0);
    }
    if *locked { lock_pages(&mut locked); }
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
