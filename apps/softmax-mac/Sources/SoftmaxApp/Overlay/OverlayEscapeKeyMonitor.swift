import AppKit

/// One AppKit monitor pair fans out Escape to every overlay host before consuming a local event.
/// Separate local monitors must not consume independently: the first would starve the others.
@MainActor
final class OverlayEscapeDispatcher {
    static let shared = OverlayEscapeDispatcher()
    private var handlers: [UUID: @MainActor () -> Bool] = [:]
    private var localMonitor: Any?
    private var globalMonitor: Any?

    func register(_ id: UUID, handler: @escaping @MainActor () -> Bool) {
        handlers[id] = handler
        guard localMonitor == nil else { return }
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self else { return event }
            return self.handleLocalEvent(event)
        }
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard event.keyCode == 53 else { return }
            Task { @MainActor in _ = self?.dismissAll() }
        }
    }

    func unregister(_ id: UUID) {
        handlers.removeValue(forKey: id)
        guard handlers.isEmpty else { return }
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        localMonitor = nil
        globalMonitor = nil
    }

    func handleLocalEvent(_ event: NSEvent) -> NSEvent? {
        guard event.keyCode == 53 else { return event }
        return dismissAll() ? nil : event
    }

    private func dismissAll() -> Bool {
        // Dismissal unregisters handlers synchronously. Snapshot first and never short-circuit.
        let callbacks = Array(handlers.values)
        var handled = false
        for callback in callbacks {
            if callback() { handled = true }
        }
        return handled
    }
}

/// Listen-only Escape subscription using shared local + global monitors (never prompts for TCC).
@MainActor
public final class AppKitOverlayEscapeKeyMonitor: OverlayEscapeKeyMonitor {
    private let id = UUID()
    private let dispatcher: OverlayEscapeDispatcher
    private var handler: (@MainActor () -> Bool)?

    public convenience init() { self.init(dispatcher: .shared) }

    init(dispatcher: OverlayEscapeDispatcher) { self.dispatcher = dispatcher }

    public func start(onEscape: @escaping @MainActor () -> Bool) {
        handler = onEscape
        dispatcher.register(id) { [weak self] in self?.handler?() ?? false }
    }

    public func stop() {
        handler = nil
        dispatcher.unregister(id)
    }
}
