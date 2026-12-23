#if canImport(Darwin)
import Darwin
import Foundation

/// Clears an adapter left behind by a dead host. The stdin lifeline is cooperative,
/// so a child that misses EOF keeps its single-instance lock and every later launch
/// exits. Only a current-user process that launchd has adopted (parent PID 1) and
/// that runs the adapter's executable name from inside its installation directory is
/// stale; its descendants go with it because they can hold the same lock. A child of
/// any live host is never touched.
enum StaleAdapterReaper {
    private struct Identity: Hashable {
        let pid: pid_t
        let seconds: UInt64
        let microseconds: UInt64
    }

    /// `executableName` rather than the full path: a staged update may have moved the
    /// bundle the orphan is running from elsewhere inside `directory`.
    static func reap(directory: URL, executableName: String) {
        // proc_pidpath reports physical paths (/private/var, not /var).
        guard let resolved = realpath(directory.path, nil) else { return }
        let prefix = String(cString: resolved) + "/"
        free(resolved)

        var pids = [pid_t](repeating: 0, count: Int(max(0, proc_listallpids(nil, 0))) + 64)
        let count = proc_listallpids(&pids, Int32(pids.count * MemoryLayout<pid_t>.size))
        guard count > 0 else { return }
        var children: [pid_t: [Identity]] = [:]
        var stale: [Identity] = []
        for pid in pids.prefix(Int(count)) where pid > 1 && pid != getpid() {
            guard let info = info(pid), info.pbi_uid == geteuid() else { continue }
            let parent = pid_t(info.pbi_ppid), identity = identity(pid, info)
            children[parent, default: []].append(identity)
            guard parent == 1 else { continue }
            var buffer = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
            guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { continue }
            let path = String(cString: buffer)
            if path.hasPrefix(prefix) && (path as NSString).lastPathComponent == executableName { stale.append(identity) }
        }
        var index = 0
        while index < stale.count {
            stale += (children[stale[index].pid] ?? []).filter { !stale.contains($0) }
            index += 1
        }
        signal(stale, SIGTERM, wait: 1)
        signal(stale, SIGKILL, wait: 0.5)
    }

    /// Bounded like `AdapterHostSupervisor.stop`. Start times guard against PID reuse.
    private static func signal(_ processes: [Identity], _ number: Int32, wait: TimeInterval) {
        for process in processes where isAlive(process) { _ = kill(process.pid, number) }
        let deadline = Date().addingTimeInterval(wait)
        while processes.contains(where: isAlive) && Date() < deadline { Thread.sleep(forTimeInterval: 0.01) }
    }

    private static func isAlive(_ process: Identity) -> Bool {
        guard let info = info(process.pid), info.pbi_status != UInt32(SZOMB) else { return false }
        return identity(process.pid, info) == process
    }

    private static func identity(_ pid: pid_t, _ info: proc_bsdinfo) -> Identity {
        Identity(pid: pid, seconds: info.pbi_start_tvsec, microseconds: info.pbi_start_tvusec)
    }

    private static func info(_ pid: pid_t) -> proc_bsdinfo? {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.stride)
        return proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size ? info : nil
    }
}
#endif
