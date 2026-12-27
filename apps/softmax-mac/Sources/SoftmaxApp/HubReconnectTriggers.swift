import AppKit
import Network
import SoftmaxCore

/// Retries an offline router link when the Mac wakes or the network comes back.
/// It belongs to the router link, not to voice, so it also works without voice.
@MainActor
final class HubReconnectTriggers {
    private let connection: HubConnection
    private var wakeObserver: (any NSObjectProtocol)?
    private var monitor: NWPathMonitor?
    private var reachable: Bool?

    init(connection: HubConnection, wakeCenter: NotificationCenter = NSWorkspace.shared.notificationCenter) {
        self.connection = connection
        wakeObserver = wakeCenter.addObserver(forName: NSWorkspace.didWakeNotification,
            object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.connection.retryAfterInterruption() }
            }
    }

    func watchNetwork() {
        guard monitor == nil else { return }
        let monitor = NWPathMonitor(); self.monitor = monitor
        monitor.pathUpdateHandler = { [weak self] path in
            let satisfied = path.status == .satisfied
            MainActor.assumeIsolated { self?.pathChanged(satisfied: satisfied) }
        }
        // The main queue keeps the updates in order.
        monitor.start(queue: .main)
    }

    /// Only a return counts: the first report and a change between two working paths do not.
    func pathChanged(satisfied: Bool) {
        let returned = reachable == false && satisfied
        reachable = satisfied
        if returned { connection.retryAfterInterruption() }
    }
}
